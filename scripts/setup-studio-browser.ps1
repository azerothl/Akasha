# Provision the same pinned driver used by the Studio browser checks.
# The path points to an existing Code Studio developer installation.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$StudioRoot)
$ErrorActionPreference = 'Stop'
$source = Resolve-Path -LiteralPath (Join-Path $StudioRoot 'node_modules/playwright-core')
$package = Get-Content -Raw -LiteralPath (Join-Path $source 'package.json') | ConvertFrom-Json
if ($package.name -ne 'playwright-core' -or $package.version -ne '1.59.1') {
    throw 'Version attendue de playwright-core 1.59.1'
}
$base = Join-Path $HOME 'akasha/tools/studio-browser/1.59.1'
$destination = Join-Path $base 'playwright-core'
if (!(Test-Path -LiteralPath $destination)) {
    New-Item -ItemType Directory -Force -Path $base | Out-Null
    Copy-Item -LiteralPath $source -Destination $destination -Recurse
}
node -e "const driver=process.argv[1];if(require(driver+'/package.json').version!=='1.59.1')process.exit(1); require(driver).chromium.launch({channel:'msedge',chromiumSandbox:true}).then(async b=>{console.log(b.version()); await b.close()})" $destination
if ($LASTEXITCODE -ne 0) {throw 'Vérification du pilote Edge impossible'}
