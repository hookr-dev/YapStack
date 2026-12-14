# Cargo test runner for Windows. Embeds the common-controls v6 manifest in a
# test binary, then runs it. tauri-build before 2.8 gives that manifest to the
# app only, so a test binary that links Tauri's dialogs dies at load with
# STATUS_ENTRYPOINT_NOT_FOUND (tauri-apps/tauri#13419). Delete this file and
# its uses after upgrading to tauri-build 2.8.
#
#   $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER = "pwsh -NoProfile -File $PWD\scripts\windows-test-runner.ps1"
#   cargo test --all
$ErrorActionPreference = 'Stop'
$exe, $rest = $args

$mt = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\mt.exe" | Select-Object -Last 1
if (-not $mt) { throw 'mt.exe not found. Install the Windows SDK.' }
$manifest = Join-Path $PSScriptRoot 'windows-test-manifest.xml'
& $mt.FullName -nologo -manifest $manifest "-outputresource:$exe;#1"
if ($LASTEXITCODE -ne 0) { throw "mt.exe failed on $exe" }

& $exe @rest
exit $LASTEXITCODE
