#!/bin/sh
# A VPN gateway inside WSL for tests, with one network behind it.
#
#   gateway.sh start SSH_PORT   (as root, VPN password on standard input)
#   gateway.sh stop
#
# The network behind it lives in its own network namespace, so this computer
# has no other way in than through the VPN. All addresses are from
# 198.18.0.0/15, which is reserved for tests and never used by real networks.
#
#   198.18.77.10  "db1.corp.test", SSH on port 22, really SSH_PORT on Windows
#   198.18.77.53  name server
#   198.18.88.0   addresses for VPN clients
#
# Everything it writes is in /run and gone after a restart of WSL.

set -eu
here=$(dirname "$(readlink -f "$0")")
dir=/run/harborterm-gateway
space=harborterm

stop() {
    systemctl stop harborterm-gateway harborterm-inside 2>/dev/null || true
    systemctl reset-failed harborterm-gateway harborterm-inside 2>/dev/null || true
    ip netns del "$space" 2>/dev/null || true
    ip link del harbor0 2>/dev/null || true
    if [ -f "$dir/ip_forward" ]; then
        cat "$dir/ip_forward" >/proc/sys/net/ipv4/ip_forward
        rm "$dir/ip_forward"
    fi
}

start() {
    ssh_port=$1
    password=$(tr -d '\r\n')
    stop
    mkdir -p "$dir"
    chmod 755 "$dir"

    ip netns add "$space"
    ip link add harbor0 type veth peer name inside0 netns "$space"
    ip addr add 198.18.77.1/24 dev harbor0
    ip link set harbor0 up
    ip -n "$space" addr add 198.18.77.10/24 dev inside0
    ip -n "$space" addr add 198.18.77.53/24 dev inside0
    ip -n "$space" link set inside0 up
    ip -n "$space" link set lo up
    ip -n "$space" route add default via 198.18.77.1
    cat /proc/sys/net/ipv4/ip_forward >"$dir/ip_forward"
    echo 1 >/proc/sys/net/ipv4/ip_forward

    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 \
        -subj /CN=vpn.corp.test -addext subjectAltName=DNS:vpn.corp.test \
        -keyout "$dir/key.pem" -out "$dir/cert.pem" 2>/dev/null
    rm -f "$dir/passwd"
    printf '%s\n%s\n' "$password" "$password" |
        ocpasswd -c "$dir/passwd" -g staff,guests tester >/dev/null

    cat >"$dir/ocserv.conf" <<EOF
auth = "plain[passwd=$dir/passwd]"
listen-host = 127.0.0.1
tcp-port = 4443
udp-port = 4443
run-as-user = ocserv
run-as-group = ocserv
socket-file = $dir/socket
pid-file = $dir/pid
server-cert = $dir/cert.pem
server-key = $dir/key.pem
isolate-workers = true
max-clients = 4
keepalive = 60
dpd = 20
try-mtu-discovery = true
cookie-timeout = 60
rekey-time = 172800
rekey-method = ssl
max-ban-score = 0
device = harborvpn
predictable-ips = true
ipv4-network = 198.18.88.0/24
dns = 198.18.77.53
default-domain = corp.test
split-dns = corp.test
split-dns = db.test
route = 198.18.77.0/24
no-route = 198.18.77.200/32
select-group = staff[Staff]
select-group = guests[Guests]
cisco-client-compat = true
dtls-legacy = true
EOF

    systemd-run --quiet --unit harborterm-inside \
        python3 "$here/inside.py" "/run/netns/$space" "$ssh_port"
    systemd-run --quiet --unit harborterm-gateway \
        ocserv --foreground --log-stderr --config "$dir/ocserv.conf"

    tries=0
    until ss -ltnH 'sport = :4443' | grep -q . &&
        ip netns exec "$space" ss -ltnH 'sport = :22' | grep -q .; do
        tries=$((tries + 1))
        if [ "$tries" -gt 50 ]; then
            journalctl -q --no-pager -n 20 -u harborterm-gateway -u harborterm-inside >&2
            echo "The gateway did not start." >&2
            exit 1
        fi
        sleep 0.1
    done

    # The same fingerprint that OpenConnect shows
    pin=$(openssl x509 -in "$dir/cert.pem" -pubkey -noout |
        openssl pkey -pubin -outform der | openssl dgst -sha256 -binary | base64)
    echo "pin-sha256:$pin"
}

case "${1:-}" in
start) start "$2" ;;
stop) stop ;;
*)
    echo "usage: gateway.sh start SSH_PORT | stop" >&2
    exit 2
    ;;
esac
