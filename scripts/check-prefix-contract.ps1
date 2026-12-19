<#
.SYNOPSIS
  Prefix-contract gate: run the frozen prefix tests and re-export the
  agent contract. Run after touching prompts.rs or resident tool definitions.
  Exits non-zero on any failure. Offline by default.
#>
param(
    [string]$TempDir = (Join-Path $env:TEMP "ziagent-contract-check")
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

Push-Location $repo
try {
    cargo test --offline -p ziagent-harness prefix_contract
    if ($LASTEXITCODE -ne 0) { throw "prefix_contract tests failed ($LASTEXITCODE)" }

    New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
    cargo run --offline -p ziagent-harness --example agent_contract -- . $TempDir
    if ($LASTEXITCODE -ne 0) { throw "agent_contract export failed ($LASTEXITCODE)" }

    Write-Output "prefix-contract gate: PASS"
}
finally {
    Pop-Location
}
