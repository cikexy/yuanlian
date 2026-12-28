param([string]$Makensis = "makensis.exe", [switch]$LocalPreview)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$version = (Select-String -Path "$root\client\Cargo.toml" -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
$dist = "$root\dist"
if ($LocalPreview) { $dist = Join-Path $dist "preview-v$version" }
$portable = "$dist\yuanlian-windows-x64"
$client = "$portable\远联.exe"
$setup = "$portable\远联系统助手安装.exe"
$icon = "$root\client\assets\AppIcon.ico"
$readme = "$root\packaging\README.txt"
New-Item -ItemType Directory -Force -Path $portable | Out-Null
Copy-Item "$root\client\target\release\yuanlian.exe" $client
Copy-Item $readme "$portable\README.txt"
if ((Get-Item $client).VersionInfo.ProductVersion -ne $version) { throw "Rebuild client for $version" }

& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:exe /platform:x64 /codepage:65001 /reference:System.ServiceProcess.dll "/win32icon:$icon" "/out:$dist\NetworkHelper.exe" "$root\packaging\windows\NetworkHelper.cs"
if ($LASTEXITCODE) { throw "NetworkHelper compilation failed" }
& "$dist\NetworkHelper.exe" --self-test
if ($LASTEXITCODE) { throw "NetworkHelper self-test failed" }

& $Makensis -V2 -INPUTCHARSET UTF8 "-DHELPER_EXE=$dist\NetworkHelper.exe" "-DICON_PATH=$icon" "-DHELPER_OUT=$setup" "$PSScriptRoot\windows-helper.nsi"
if ($LASTEXITCODE) { throw "Helper installer build failed" }
& $Makensis -V2 -INPUTCHARSET UTF8 "-DVERSION=$version" "-DSOURCE_EXE=$client" "-DICON_PATH=$icon" "-DHELPER_SETUP=$setup" "-DREADME_PATH=$readme" "-DOUT_FILE=$dist\YuanLian-Setup-$version-x64.exe" "$PSScriptRoot\windows-installer.nsi"
if ($LASTEXITCODE) { throw "Client installer build failed" }
Compress-Archive -Force -Path $client,$setup,"$portable\README.txt" -DestinationPath "$dist\yuanlian-windows-x64.zip"
Get-ChildItem $dist | Format-Table Name, Length
