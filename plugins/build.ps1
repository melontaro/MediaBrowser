# Run from a VS x64 developer shell with the Windows SDK.
param([string]$Destination="target/debug/plugins")
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
$dest=[IO.Path]::GetFullPath($Destination)
$versions=@{'38'='8b4844bd4b193ba9e54487ed397a777993cbad56';'40'='425ce416bb218b28caeec47b317aa57cd7140375';'41'='77a5db0ec6d16331f5efbaa7662bba9355bd3424';'42'='0cc0803ea7003a51a1939b87262c8bedb4986494'}
New-Item -ItemType Directory -Force $dest | Out-Null
foreach($v in $versions.Keys){
 $dir="$root\target\spine$v"
 if(!(Test-Path "$dir\.git")){
   git init -q $dir
   git -C $dir remote add origin https://github.com/EsotericSoftware/spine-runtimes.git
   git -C $dir sparse-checkout set spine-c/spine-c examples/spineboy/export
   git -C $dir fetch --depth=1 --filter=blob:none origin $versions[$v]
   git -C $dir checkout -q FETCH_HEAD
 }
 if((git -C $dir rev-parse HEAD) -ne $versions[$v]){throw "Unexpected runtime revision $v"}
 $src="$dir\spine-c\spine-c"
 $obj="$root\target\obj$v"
 New-Item -ItemType Directory -Force $obj | Out-Null
 Push-Location $obj
 try {
   $files=(Get-ChildItem "$src\src\spine\*.c").FullName
   & cl.exe /nologo /MP /O2 /MT /LD /utf-8 /std:c11 /D_CRT_SECURE_NO_WARNINGS "/DVERSION=$v" "/I$src\include" "$PSScriptRoot\bridge.c" $files /link "/OUT:$dest\spine$v.dll"
   if($LASTEXITCODE){throw "DLL $v failed"}
   Copy-Item "$dir\LICENSE" "$dest\LICENSE-spine$v.txt"
 } finally { Pop-Location }
}
