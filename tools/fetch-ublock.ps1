# Downloads uBlock Origin's official releases, unmodified, into .\extensions (or -Out).
# Versions and sums are also in src/ubo.rs and THIRD-PARTY.md: change all of them together.
param([string]$Out = 'extensions')
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
New-Item -ItemType Directory -Force $Out | Out-Null
$files = @(
    @('ublock.zip', 'https://github.com/gorhill/uBlock/releases/download/1.78.0/uBlock0_1.78.0.chromium.zip', '7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e'),
    @('ublock-lite.zip', 'https://github.com/uBlockOrigin/uBOL-home/releases/download/2026.1218.1630/uBOLite_2026.1218.1630.chromium.zip', '2d2e82a714af645f79a7701dc145f4a0bbf75f966df007bc3830b123f62b14c7')
)
foreach ($f in $files) {
    $to = Join-Path $Out $f[0]
    if ((Test-Path $to) -and (Get-FileHash $to -Algorithm SHA256).Hash -eq $f[2]) { "$($f[0]): already there"; continue }
    Invoke-WebRequest -UseBasicParsing $f[1] -OutFile "$to.part"
    if ((Get-FileHash "$to.part" -Algorithm SHA256).Hash -ne $f[2]) { Remove-Item "$to.part"; throw "$($f[0]): the sha256 does not match" }
    Move-Item -Force "$to.part" $to
    "$($f[0]): verified"
}
