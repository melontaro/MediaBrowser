# Dot-source from PowerShell 7 to configure only the current shell.
$ErrorActionPreference='Stop'
$repo=Split-Path $PSScriptRoot
$work="$repo\target"
New-Item -Type Directory -Force $work | Out-Null
$env:PATH="$HOME\.cargo\bin;$env:PATH"
if(!(Get-Command cargo -ErrorAction SilentlyContinue)){throw 'Install Rust stable x86_64-pc-windows-msvc first.'}
$vswhere="${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs=& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if(!$vs){throw 'Install MSVC x64 build tools first.'}
$msvc=(Get-ChildItem -Directory "$vs\VC\Tools\MSVC" | Sort-Object Name -Descending | Select-Object -First 1).FullName
function Get-MediaBrowserArchive([string]$Url,[string]$File,[string]$Digest){
 if(!(Test-Path -LiteralPath $File)){Invoke-WebRequest -Uri $Url -OutFile $File}
 if((Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash -ne $Digest){throw "Checksum mismatch: $File"}
}
$sdkHashes=@{
 'microsoft.windows.sdk.cpp.x64'='CE31D6D47C1333C79501814538AD5F9DBDFB78AC0123FB0EC7978FCCBC6A7E82'
 'microsoft.windows.sdk.cpp'='21DFB5DB3397425EE428E0FD54CEDC51AF52DDD10C82433A7CDB483ECBB284AD'
}
$sdk="$work\c"
$i="$sdk\Include\10.0.26100.0"
if(!(Test-Path "$sdk\um\x64\kernel32.lib") -or !(Test-Path "$i\um\windows.h")){
 foreach($pkg in $sdkHashes.Keys){
   Get-MediaBrowserArchive "https://api.nuget.org/v3-flatcontainer/$pkg/10.0.26100.3916/$pkg.10.0.26100.3916.nupkg" "$work\$pkg.zip" $sdkHashes[$pkg]
   tar.exe -xf "$work\$pkg.zip" -C $work 'c/*'
   if($LASTEXITCODE){throw 'SDK extraction failed'}
 }
}
$env:PATH="$msvc\bin\Hostx64\x64;$env:PATH"
$env:LIB="$msvc\lib\x64;$sdk\ucrt\x64;$sdk\um\x64"
$env:INCLUDE="$msvc\include;$i\ucrt;$i\um;$i\shared;$i\winrt"
if(!(Test-Path "$work\wix\light.exe")){
 Get-MediaBrowserArchive 'https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip' "$work\wix.zip" '6AC824E1642D6F7277D0ED7EA09411A508F6116BA6FAE0AA5F2C7DAA2FF43D31'
 Expand-Archive "$work\wix.zip" "$work\wix" -Force
}
