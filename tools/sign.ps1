<#
Signs winforge.exe with a code-signing certificate, so Windows shows who published it.

  .\tools\sign.ps1 -Thumbprint 0123ABCD...      certificate in your Windows store, or on a USB token
  .\tools\sign.ps1 -Pfx C:\keys\publisher.pfx   certificate in a file; asks for its password

Run it after every release build. The time stamp keeps the signature valid after the certificate expires.
#>
[CmdletBinding(DefaultParameterSetName = 'Store')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Store')][string]$Thumbprint,
    [Parameter(Mandatory, ParameterSetName = 'File')][string]$Pfx,
    [Parameter(ParameterSetName = 'File')][securestring]$Password,
    [string]$Exe = (Join-Path $PSScriptRoot '..\target\release\winforge.exe'),
    # Address of an RFC 3161 time stamp server; use the one your certificate provider names. Empty turns it off.
    [string]$TimestampServer = 'http://timestamp.digicert.com'
)
$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $Exe)) { throw "Not found: $Exe. Run 'cargo build --release' first." }

if ($PSCmdlet.ParameterSetName -eq 'File') {
    if (-not $Password) { $Password = Read-Host 'Certificate password' -AsSecureString }
    $file = (Resolve-Path -LiteralPath $Pfx).ProviderPath
    $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $file, $Password
} else {
    $id = $Thumbprint -replace '[^0-9A-Fa-f]'
    $cert = Get-ChildItem Cert:\CurrentUser\My, Cert:\LocalMachine\My | Where-Object Thumbprint -eq $id | Select-Object -First 1
    if (-not $cert) { throw "No certificate with thumbprint $id in your personal store." }
}
if (-not $cert.HasPrivateKey) { throw 'This certificate has no private key, so it cannot sign.' }
$usages = $cert.Extensions | Where-Object { $_ -is [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension] }
if (-not ($usages.EnhancedKeyUsages | Where-Object Value -eq '1.3.6.1.5.5.7.3.3')) { throw 'This certificate is not meant for code signing.' }

$sign = @{ LiteralPath = $Exe; Certificate = $cert; HashAlgorithm = 'SHA256'; IncludeChain = 'NotRoot' }
if ($TimestampServer) { $sign.TimestampServer = $TimestampServer }
$null = Set-AuthenticodeSignature @sign

$result = Get-AuthenticodeSignature -LiteralPath $Exe
if (-not $result.SignerCertificate -or $result.SignerCertificate.Thumbprint -ne $cert.Thumbprint) { throw "Signing failed: $($result.StatusMessage)" }
if ($TimestampServer -and -not $result.TimeStamperCertificate) { throw 'Signed, but the time stamp is missing. Check the connection and sign again.' }
if ($result.Status -ne 'Valid') { Write-Warning "Signed, but this PC does not trust the certificate: $($result.StatusMessage)" }
"Publisher: $($cert.Subject)"
"SHA-256:   $((Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash.ToLower())"
