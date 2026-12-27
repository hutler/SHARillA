# Windows PowerShell 5.1 / PowerShell 7. Run as the dedicated local account.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Listen,
    [Parameter(Mandatory)][string]$Origin,
    [Parameter(Mandatory)][string]$DataDir,
    [Parameter(Mandatory)][string]$TlsCert,
    [Parameter(Mandatory)][string]$TlsKey,
    [switch]$Initialize,
    [string]$Issuer, [string]$Client, [string]$Reader,
    [string]$ClientSecretFile, [string]$Ca
)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'sharilla.exe'
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Place this script beside sharilla.exe.' }
$root = Get-Item -LiteralPath $DataDir
if (!$root.PSIsContainer -or $root.PSProvider.Name -ne 'FileSystem' -or $root.FullName.StartsWith('\\')) {
    throw 'Use an existing, private directory on a local disk.'
}
$db = Join-Path $root.FullName 'sharilla.db'
$files = Join-Path $root.FullName 'files'
$owner = Join-Path $root.FullName 'owner.key'
$parameters = @('--db', $db, '--files', $files, '--owner-key-file', $owner,
    '--listen', $Listen, '--origin', $Origin, '--tls-cert', $TlsCert, '--tls-key', $TlsKey)
if ($Issuer -or $Client -or $Reader -or $ClientSecretFile -or $Ca) {
    if (!$Issuer -or !$Client -or !$Reader -or !$ClientSecretFile) { throw 'Incomplete PSina web binding.' }
    $parameters += @('--issuer', $Issuer, "--client=$Client", "--reader=$Reader", '--client-secret-file', $ClientSecretFile)
    if ($Ca) { $parameters += @('--ca', $Ca) }
}
if ($Initialize) {
    if ((Test-Path -LiteralPath $db) -or (Test-Path -LiteralPath $files) -or (Test-Path -LiteralPath $owner)) {
        throw 'Data already present. Do not initialize an existing instance.'
    }
    $value = & $exe --generate-key
    if ($LASTEXITCODE -ne 0 -or $value -cnotmatch '^[A-Za-z0-9_-]{43}$') { throw 'Owner key generation failed.' }
    $stream = [IO.File]::Open($owner, 'CreateNew', 'Write', 'None')
    try {
        $bytes = [Text.Encoding]::ASCII.GetBytes($value)
        $stream.Write($bytes, 0, $bytes.Length)
    } finally { $stream.Dispose() }
    Write-Host 'Created owner.key in the private data directory. Omit -Initialize on restart.'
}
if (!(Test-Path -LiteralPath $owner -PathType Leaf)) { throw 'Missing owner.key. For a new instance use -Initialize.' }
& $exe @parameters
if ($LASTEXITCODE -ne 0) { throw "SHARillA exited with code $LASTEXITCODE." }
