param([string]$Wix="target\wix",[switch]$ReusePlugins)
$ErrorActionPreference='Stop'
Push-Location (Split-Path $PSScriptRoot)
try{
 cargo build --locked --release
 if($LASTEXITCODE){throw "Rust build failed"}
 if(!$ReusePlugins){
   & ./plugins/build.ps1 target/release/plugins
   & ./native/basis.ps1 target/release/plugins
 }
 $manifest=(cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json)
 if(!$manifest){throw "Missing cargo metadata"}
 $version=($manifest.packages | Where-Object name -eq "mediabrowser").version
 $msiVersion=if($version -eq "1.0.0-rc.1"){"0.99.1"}elseif($version -match '^\d+\.\d+\.\d+$'){$version}else{throw "Define MSI version for $version"}
 $notes=foreach($p in $manifest.packages | Sort-Object name){
   "$($p.name) $($p.version)   $($p.license)   $($p.repository)"
   if($p.source){
    Get-ChildItem -LiteralPath (Split-Path $p.manifest_path) -File | Where-Object Name -Match '^(LICENSE|COPYING|NOTICE|LICENCE)' | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw -Encoding UTF8 }
   }
 }
 $notices=@('packaging/Spine-Runtimes-License-Agreement.txt','target/basis/NOTICE')
 @((Get-Content -LiteralPath $notices -Raw -Encoding UTF8)) + $notes | Set-Content -Encoding utf8 target/THIRD-PARTY.txt
 $out="target\packages"
 $stage="target\staging-$([guid]::NewGuid())"
 New-Item -ItemType Directory -Force $out,"$stage\plugins" | Out-Null
 Copy-Item target/release/mediabrowser.exe,LICENSE,README.md,target/THIRD-PARTY.txt $stage
 $files=@('basis.dll','LICENSE-basis.txt','LICENSE-zstd.txt')
 foreach($v in '38','40','41','42'){$files+="spine$v.dll","LICENSE-spine$v.txt"}
 foreach($file in $files){Copy-Item -LiteralPath "target/release/plugins/$file" "$stage\plugins"}
 Set-Content "$stage\portable.flag" 'portable'
 Compress-Archive -Path "$stage\*" -DestinationPath "$out\MediaBrowser-$version-portable-x64.zip" -Force
 & "$Wix\candle.exe" -nologo -arch x64 "-dMsiVersion=$msiVersion" "-dBin=$stage" -out target\MediaBrowser.wixobj packaging\windows.wxs
 if($LASTEXITCODE){throw "WiX compilation failed"}
 & "$Wix\light.exe" -nologo -out "$out\MediaBrowser-$version-x64.msi" target\MediaBrowser.wixobj
 if($LASTEXITCODE){throw "WiX link failed"}
 Get-FileHash "$out\MediaBrowser-$version-*.zip","$out\MediaBrowser-$version-*.msi" | Format-List Path,Hash
}finally{Pop-Location}
