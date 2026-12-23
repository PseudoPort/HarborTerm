# Builds libopenconnect-5.dll for Windows and puts it in target\openconnect\bin
# together with the libraries it needs.
#
# Needs cmake, ninja, git and llvm-mingw, all of them from Scoop. No
# administrator rights. Downloads about 20 MB the first time and checks every
# file against the checksums in this folder before using it.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$here = $PSScriptRoot
$out = Join-Path (Split-Path (Split-Path $here)) 'target\openconnect'
$downloads = Join-Path $out 'downloads'
$source = Join-Path $out 'source'
$libs = Join-Path $out 'libs'
$build = Join-Path $out 'build'
$bin = Join-Path $out 'bin'
New-Item -ItemType Directory -Force $downloads, $source, $libs, $bin | Out-Null

function Invoke-Tool {
    param([string]$Name, [string[]]$Arguments)
    & $Name @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Name stopped with exit code $LASTEXITCODE" }
}

function Get-CheckedFile {
    param([string]$Url, [string]$Sha256)
    $file = Join-Path $downloads (Split-Path $Url -Leaf)
    if (-not (Test-Path $file)) {
        Invoke-WebRequest -Uri $Url -OutFile $file -UseBasicParsing
    }
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $Sha256) {
        throw "The checksum of $file is wrong. Remove the file and try again."
    }
    $file
}

$tar = Join-Path $env:SystemRoot 'System32\tar.exe'

# 1. The libraries, ready-made by MSYS2
$stamp = Join-Path $libs 'windows-libs.sha256'
$list = Join-Path $here 'windows-libs.sha256'
if (-not (Test-Path $stamp) -or (Get-FileHash $stamp).Hash -ne (Get-FileHash $list).Hash) {
    foreach ($line in Get-Content $list) {
        $sha, $name = $line -split '\s+', 2
        $file = Get-CheckedFile "https://repo.msys2.org/mingw/clang64/$name" $sha
        Invoke-Tool $tar @('-xf', $file, '-C', $libs)
    }
    Copy-Item $list $stamp
}

# 2. OpenConnect itself, with our patches
$version = '9.21'
$tarball = Get-CheckedFile "https://www.infradead.org/openconnect/download/openconnect-$version.tar.gz" `
    '5B32369467DB6E5F317AA1ED12CFCBB81ED00BDBC765450B6BFCBDC300944A58'
Invoke-Tool $tar @('-xf', $tarball, '-C', $source)
$tree = Join-Path $source "openconnect-$version"
# Without the ceiling, git would look at this repository and skip the files.
$env:GIT_CEILING_DIRECTORIES = $source
foreach ($patch in Get-ChildItem $here -Filter '*.patch' | Sort-Object Name) {
    Invoke-Tool git @('-C', $tree, '-c', 'core.autocrlf=false', 'apply', $patch.FullName)
}

# 3. Build
Invoke-Tool cmake @('-S', $here, '-B', $build, '-G', 'Ninja', '-DCMAKE_BUILD_TYPE=Release',
    '-DCMAKE_C_COMPILER=x86_64-w64-mingw32-clang',
    "-DOPENCONNECT_SOURCE=$($tree.Replace('\', '/'))",
    "-DOPENCONNECT_LIBS=$((Join-Path $libs 'clang64').Replace('\', '/'))")
Invoke-Tool cmake @('--build', $build)

# 4. Copy the DLL and every library it needs, and nothing more
$queue = [System.Collections.Generic.Queue[string]]::new()
$queue.Enqueue((Join-Path $build 'libopenconnect-5.dll'))
$done = @{}
while ($queue.Count -gt 0) {
    $file = $queue.Dequeue()
    $name = Split-Path $file -Leaf
    if ($done[$name]) { continue }
    $done[$name] = $true
    Copy-Item $file $bin -Force
    $needs = & llvm-readobj --coff-imports $file | Select-String '^\s+Name: (\S+\.dll)$'
    if ($LASTEXITCODE -ne 0) { throw "llvm-readobj could not read $name" }
    foreach ($match in $needs) {
        $path = Join-Path $libs "clang64\bin\$($match.Matches[0].Groups[1].Value)"
        if (Test-Path $path) { $queue.Enqueue($path) }
    }
}
Get-ChildItem $bin -Filter *.dll | Select-Object Name, Length

# 5. The licenses allow all this as long as people get the texts and the sources
$licenses = Join-Path $out 'licenses'
$ours = Join-Path $licenses 'openconnect'
New-Item -ItemType Directory -Force $ours | Out-Null
Copy-Item (Join-Path $libs 'clang64\share\licenses\*') $licenses -Recurse -Force
# Some packages come without their text.
Copy-Item (Join-Path $here 'licenses\*') $licenses -Recurse -Force
foreach ($name in 'COPYING.LGPL', 'AUTHORS') { Copy-Item (Join-Path $tree $name) $ours -Force }
$sources = foreach ($line in Get-Content $list) {
    $package = Join-Path $downloads ($line -split '\s+', 2)[1]
    $about = Invoke-Tool $tar @('-xOf', $package, '.PKGINFO')
    $base = ($about | Select-String '^pkgbase = (\S+)').Matches[0].Groups[1].Value
    $version = ($about | Select-String '^pkgver = (\S+)').Matches[0].Groups[1].Value
    "https://repo.msys2.org/mingw/sources/$base-$version.src.tar.zst"
}
@(
    'HarborTerm uses these libraries as separate files, and you may replace them. Their licenses are in'
    'the folders next to this file. Their sources are here:'
    ''
    'https://www.infradead.org/openconnect/download/openconnect-9.21.tar.gz'
    'https://github.com/PseudoPort/HarborTerm/tree/main/native/openconnect (our changes to it)'
    $sources | Sort-Object -Unique
) | Set-Content (Join-Path $licenses 'SOURCES.txt') -Encoding utf8
