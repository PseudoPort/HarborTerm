//! Signs in with a key when there is one, and otherwise asks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use harborterm_core::address::Hop;
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse as Reply};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::ssh_encoding::Encode;
use russh::keys::ssh_key::private::KeypairData;
use russh::keys::ssh_key::{self, Signature};
use russh::keys::{HashAlg, PrivateKey, PublicKey, load_secret_key, signature};
use russh::{MethodKind, MethodSet, Signer};

use crate::link::Client;
use crate::{Error, Field, Form, Prompt, Secret, SecretId};

/// Wrong answers before we give up. Many hosts close the connection after that.
const TRIES: usize = 3;
const DEFAULT_KEYS: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];
/// A stuck agent must not stop the sign-in.
const AGENT_PATIENCE: Duration = Duration::from_secs(2);

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// What the person typed. It stays in memory while a tab is open, so a lost
/// connection comes back without questions.
#[derive(Clone, Default)]
pub(crate) struct Answers {
    secrets: HashMap<SecretId, Secret>,
    /// User names of hosts that have none in their address.
    users: HashMap<String, String>,
}

struct SignIn<'a> {
    session: &'a mut Handle<Client>,
    hop: &'a Hop,
    user: String,
    methods: MethodSet,
    asker: Asker<'a>,
}

struct Asker<'a> {
    host: &'a str,
    user: Option<String>,
    prompt: &'a Arc<dyn Prompt>,
    answers: &'a mut Answers,
}

/// `only_key` is for the host that `key_file` was chosen for. Jump hosts can
/// use every key.
pub(crate) async fn sign_in(
    session: &mut Handle<Client>,
    hop: &Hop,
    key_file: Option<&str>,
    only_key: bool,
    prompt: &Arc<dyn Prompt>,
    answers: &mut Answers,
) -> Result<(), Error> {
    let mut asker = Asker {
        host: &hop.host,
        user: hop.user.clone(),
        prompt,
        answers,
    };
    let user = asker.user_name().await?;
    let methods = match session.authenticate_none(&user).await? {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods,
    };
    let mut attempt = SignIn {
        session,
        hop,
        user,
        methods,
        asker,
    };
    if attempt.with_keys(key_file, only_key).await? || attempt.with_answers().await? {
        return Ok(());
    }
    if attempt.methods.is_empty() && attempt.session.is_closed() {
        return Err(Error::Closed(hop.host.clone()));
    }
    Err(Error::SignIn {
        host: hop.host.clone(),
        user: attempt.user,
    })
}

impl SignIn<'_> {
    fn allows(&self, method: MethodKind) -> bool {
        self.methods.contains(&method)
    }

    /// Returns true when the host lets us in.
    async fn with_keys(&mut self, key_file: Option<&str>, only_key: bool) -> Result<bool, Error> {
        if !self.allows(MethodKind::PublicKey) {
            return Ok(false);
        }
        let mut files = Vec::new();
        if let Some(path) = key_file {
            files.push(FileKey::load(path.to_owned(), &mut self.asker).await?);
        }
        let chosen = files.first().map(|file| file.key.public_key().clone());
        let only = chosen.filter(|_| only_key);
        if only.is_none()
            && let Some(home) = std::env::home_dir()
        {
            for name in DEFAULT_KEYS {
                let path = home.join(".ssh").join(name).to_string_lossy().into_owned();
                // One of these is often missing or in an unusual format.
                if let Ok(key) = FileKey::read(&path) {
                    files.push(FileKey { path, key });
                }
            }
        }

        let mut tried: Vec<PublicKey> = Vec::new();
        if let Some((mut agent, keys)) = agent_keys().await {
            for key in keys {
                if only
                    .as_ref()
                    .is_some_and(|only| only.key_data() != key.key_data())
                {
                    continue;
                }
                if self.try_key(&key, &mut AgentSigner(&mut agent)).await? {
                    return Ok(true);
                }
                if !self.allows(MethodKind::PublicKey) {
                    return Ok(false);
                }
                tried.push(key);
            }
        }
        for file in files {
            let key = file.key.public_key().clone();
            if tried.iter().any(|tried| tried.key_data() == key.key_data()) {
                continue;
            }
            // The signer needs the asker while the session waits for it.
            let mut asker = Asker {
                host: self.asker.host,
                user: self.asker.user.clone(),
                prompt: self.asker.prompt,
                answers: &mut *self.asker.answers,
            };
            let mut signer = FileSigner {
                file: &file,
                asker: &mut asker,
            };
            let hash = rsa_hash(self.session, &key).await?;
            let result = self
                .session
                .authenticate_publickey_with(&self.user, key.clone(), hash, &mut signer)
                .await?;
            if self.took(result) {
                return Ok(true);
            }
            if !self.allows(MethodKind::PublicKey) {
                return Ok(false);
            }
            tried.push(key);
        }
        Ok(false)
    }

    async fn try_key(
        &mut self,
        key: &PublicKey,
        signer: &mut AgentSigner<'_>,
    ) -> Result<bool, Error> {
        let hash = rsa_hash(self.session, key).await?;
        let result = self
            .session
            .authenticate_publickey_with(&self.user, key.clone(), hash, signer)
            .await;
        match result {
            Ok(result) => Ok(self.took(result)),
            // The person said no in the agent, or the key is locked.
            Err(AgentError::Agent) => Ok(false),
            Err(AgentError::Session) => Err(russh::Error::Disconnect.into()),
        }
    }

    fn took(&mut self, result: AuthResult) -> bool {
        match result {
            AuthResult::Success => true,
            AuthResult::Failure {
                remaining_methods, ..
            } => {
                self.methods = remaining_methods;
                false
            }
        }
    }

    /// Passwords and one-time codes.
    async fn with_answers(&mut self) -> Result<bool, Error> {
        let mut problem = None;
        let mut has_questions = true;
        let mut wrong = 0;
        while wrong < TRIES {
            let accepted;
            if has_questions && self.allows(MethodKind::KeyboardInteractive) {
                let asked;
                (accepted, asked) = self.answer_questions(problem.take()).await?;
                if !asked && accepted == Outcome::No {
                    // The host offers this way but has nothing to ask.
                    has_questions = false;
                    continue;
                }
            } else if self.allows(MethodKind::Password) {
                let password = self.password("Password", problem.take()).await?;
                let result = self
                    .session
                    .authenticate_password(&self.user, password.as_str())
                    .await?;
                accepted = match &result {
                    AuthResult::Failure {
                        partial_success: true,
                        ..
                    } => Outcome::Partly,
                    AuthResult::Success => Outcome::Yes,
                    AuthResult::Failure { .. } => Outcome::No,
                };
                self.took(result);
            } else {
                return Ok(false);
            }
            match accepted {
                Outcome::Yes => return Ok(true),
                Outcome::Partly => {}
                Outcome::No => {
                    wrong += 1;
                    problem = Some("The host did not accept that. Try again.".to_owned());
                }
            }
        }
        Ok(false)
    }

    async fn password(&mut self, label: &str, problem: Option<String>) -> Result<Secret, Error> {
        let id = SecretId::Password {
            user: self.user.clone(),
            host: self.hop.host.clone(),
            port: self.hop.port,
        };
        self.asker.secret(id, label, None, problem).await
    }

    /// Also returns whether the host asked anything at all.
    async fn answer_questions(
        &mut self,
        mut problem: Option<String>,
    ) -> Result<(Outcome, bool), Error> {
        let mut asked = false;
        let mut reply = self
            .session
            .authenticate_keyboard_interactive_start(&self.user, None)
            .await?;
        loop {
            let answers = match reply {
                Reply::Success => return Ok((Outcome::Yes, asked)),
                Reply::Failure {
                    remaining_methods,
                    partial_success,
                } => {
                    self.methods = remaining_methods;
                    let outcome = if partial_success {
                        Outcome::Partly
                    } else {
                        Outcome::No
                    };
                    return Ok((outcome, asked));
                }
                Reply::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => {
                    let message = [name, instructions]
                        .map(|text| text.trim().to_owned())
                        .into_iter()
                        .filter(|text| !text.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let message = (!message.is_empty()).then_some(message);
                    match prompts.as_slice() {
                        // A text without a question.
                        [] => {
                            if let Some(message) = message {
                                self.asker.prompt.notice(&message);
                            }
                            Vec::new()
                        }
                        [only] if !asked && !only.echo && is_password(&only.prompt) => {
                            asked = true;
                            let id = SecretId::Password {
                                user: self.user.clone(),
                                host: self.hop.host.clone(),
                                port: self.hop.port,
                            };
                            let label = clean(&only.prompt);
                            let problem = problem.take();
                            vec![self.asker.secret(id, &label, message, problem).await?]
                        }
                        _ => {
                            asked = true;
                            let fields = prompts
                                .iter()
                                .map(|prompt| Field {
                                    label: clean(&prompt.prompt),
                                    hidden: !prompt.echo,
                                })
                                .collect();
                            self.asker
                                .ask(message, problem.take(), fields, None)
                                .await?
                        }
                    }
                }
            };
            let answers = answers.iter().map(|answer| answer.to_string()).collect();
            reply = self
                .session
                .authenticate_keyboard_interactive_respond(answers)
                .await?;
        }
    }
}

#[derive(PartialEq, Eq)]
enum Outcome {
    Yes,
    /// Right so far, and the host wants something more.
    Partly,
    No,
}

fn clean(label: &str) -> String {
    label.trim().trim_end_matches(':').to_owned()
}

/// Whether this is the same password every time, and not a code or a new one.
fn is_password(label: &str) -> bool {
    let label = label.to_lowercase();
    label.contains("password")
        && !["one-time", "one time", "otp", "code", "token", "new"]
            .iter()
            .any(|word| label.contains(word))
}

impl Asker<'_> {
    async fn ask(
        &mut self,
        message: Option<String>,
        problem: Option<String>,
        fields: Vec<Field>,
        secret: Option<SecretId>,
    ) -> Result<Vec<Secret>, Error> {
        let count = fields.len();
        let form = Form {
            host: self.host.to_owned(),
            user: self.user.clone(),
            message,
            problem,
            fields,
            secret,
        };
        match self.prompt.fill_in(form).await {
            Some(answers) if answers.len() == count => Ok(answers),
            _ => Err(Error::Cancelled),
        }
    }

    async fn user_name(&mut self) -> Result<String, Error> {
        let known = self.user.clone();
        if let Some(user) = known.or_else(|| self.answers.users.get(self.host).cloned()) {
            self.user = Some(user.clone());
            return Ok(user);
        }
        let field = Field {
            label: "User name".into(),
            hidden: false,
        };
        let answer = self.ask(None, None, vec![field], None).await?;
        let user = answer.first().map_or("", |name| name.trim()).to_owned();
        if user.is_empty() {
            return Err(Error::Cancelled);
        }
        self.answers.users.insert(self.host.into(), user.clone());
        self.user = Some(user.clone());
        Ok(user)
    }

    /// Uses the answer from last time, unless that was the problem.
    async fn secret(
        &mut self,
        id: SecretId,
        label: &str,
        message: Option<String>,
        problem: Option<String>,
    ) -> Result<Secret, Error> {
        if problem.is_none()
            && let Some(secret) = self.answers.secrets.get(&id)
        {
            return Ok(secret.clone());
        }
        let field = Field {
            label: label.to_owned(),
            hidden: true,
        };
        let mut answers = self
            .ask(message, problem, vec![field], Some(id.clone()))
            .await?;
        let secret = answers.pop().ok_or(Error::Cancelled)?;
        self.answers.secrets.insert(id, secret.clone());
        Ok(secret)
    }
}

/// RSA keys can sign in three ways, and the host says which one it knows.
async fn rsa_hash(session: &Handle<Client>, key: &PublicKey) -> Result<Option<HashAlg>, Error> {
    if !key.algorithm().is_rsa() {
        return Ok(None);
    }
    Ok(session.best_supported_rsa_hash().await?.flatten())
}

struct FileKey {
    path: String,
    /// May still be locked. The public part is always readable.
    key: PrivateKey,
}

impl FileKey {
    fn read(path: &str) -> Result<PrivateKey, russh::keys::Error> {
        let text = Secret::new(std::fs::read_to_string(expand(path))?);
        match PrivateKey::from_openssh(text.as_str()) {
            Ok(key) => Ok(key),
            // Older formats, which hide the public part when they are locked.
            Err(_) => load_secret_key(expand(path), None),
        }
    }

    async fn load(path: String, asker: &mut Asker<'_>) -> Result<Self, Error> {
        let key = match Self::read(&path) {
            Err(russh::keys::Error::KeyIsEncrypted) => {
                unlock(&path, asker, |passphrase| {
                    load_secret_key(expand(&path), Some(passphrase)).ok()
                })
                .await?
            }
            Ok(key) => key,
            Err(error) => {
                return Err(Error::KeyFile {
                    path,
                    reason: error.to_string(),
                });
            }
        };
        Ok(Self { path, key })
    }
}

fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~"), std::env::home_dir()) {
        (Some(rest), Some(home)) if rest.starts_with(['/', '\\']) => home.join(&rest[1..]),
        _ => path.into(),
    }
}

async fn unlock(
    path: &str,
    asker: &mut Asker<'_>,
    open: impl Fn(&str) -> Option<PrivateKey>,
) -> Result<PrivateKey, Error> {
    let mut problem = None;
    for _ in 0..TRIES {
        let id = SecretId::Passphrase {
            file: path.to_owned(),
        };
        let label = format!("Passphrase of {path}");
        let passphrase = asker.secret(id, &label, None, problem.take()).await?;
        if let Some(key) = open(&passphrase) {
            return Ok(key);
        }
        problem = Some("This passphrase does not open the key. Try again.".to_owned());
    }
    Err(Error::KeyFile {
        path: path.to_owned(),
        reason: "the passphrase is wrong".into(),
    })
}

/// Unlocks the key only after the host has said that it wants this one.
struct FileSigner<'a, 'b> {
    file: &'a FileKey,
    asker: &'a mut Asker<'b>,
}

impl Signer for FileSigner<'_, '_> {
    type Error = Error;

    async fn auth_sign(
        &mut self,
        _: &AgentIdentity,
        hash: Option<HashAlg>,
        mut data: Vec<u8>,
    ) -> Result<Vec<u8>, Error> {
        let FileKey { path, key } = self.file;
        let unlocked;
        let key = if key.is_encrypted() {
            unlocked = unlock(path, self.asker, |passphrase| key.decrypt(passphrase).ok()).await?;
            &unlocked
        } else {
            key
        };
        sign(key, hash, &mut data).map_err(|error| Error::KeyFile {
            path: path.clone(),
            reason: error.to_string(),
        })?;
        Ok(data)
    }
}

/// The host wants the signature right behind the data that it covers.
fn sign(key: &PrivateKey, hash: Option<HashAlg>, data: &mut Vec<u8>) -> ssh_key::Result<()> {
    let signature: Signature = match key.key_data() {
        KeypairData::Rsa(rsa) => signature::Signer::try_sign(&(rsa, hash), data)?,
        _ => signature::Signer::try_sign(key, data)?,
    };
    let mut encoded = Vec::new();
    signature.encode(&mut encoded)?;
    encoded.encode(data)?;
    Ok(())
}

/// The keys in the running SSH agent, when there is one.
async fn agent_keys() -> Option<(Agent, Vec<PublicKey>)> {
    let ask = async {
        let mut agent = open_agent().await?;
        let keys = agent.request_identities().await.ok()?;
        let keys = keys
            .into_iter()
            .filter_map(|identity| match identity {
                AgentIdentity::PublicKey { key, .. } => Some(key),
                AgentIdentity::Certificate { .. } => None,
            })
            .collect();
        Some((agent, keys))
    };
    tokio::time::timeout(AGENT_PATIENCE, ask).await.ok()?
}

#[cfg(windows)]
async fn open_agent() -> Option<Agent> {
    const WINDOWS_AGENT: &str = r"\\.\pipe\openssh-ssh-agent";
    if let Ok(agent) = AgentClient::connect_named_pipe(WINDOWS_AGENT).await {
        return Some(agent.dynamic());
    }
    let agent = AgentClient::connect_pageant().await.ok()?;
    Some(agent.dynamic())
}

#[cfg(unix)]
async fn open_agent() -> Option<Agent> {
    Some(AgentClient::connect_env().await.ok()?.dynamic())
}

struct AgentSigner<'a>(&'a mut Agent);

enum AgentError {
    Agent,
    Session,
}

impl From<russh::SendError> for AgentError {
    fn from(_: russh::SendError) -> Self {
        Self::Session
    }
}

impl Signer for AgentSigner<'_> {
    type Error = AgentError;

    async fn auth_sign(
        &mut self,
        key: &AgentIdentity,
        hash: Option<HashAlg>,
        data: Vec<u8>,
    ) -> Result<Vec<u8>, AgentError> {
        self.0
            .sign_request(key, hash, data)
            .await
            .map_err(|_| AgentError::Agent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lasting_password_is_remembered() {
        for label in ["Password: ", "me@web's password:", "Vault Password"] {
            assert!(is_password(label), "{label}");
        }
        for label in ["Verification code:", "One-time password", "New password:"] {
            assert!(!is_password(label), "{label}");
        }
    }
}
