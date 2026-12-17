param([string]$Destination='target/debug/plugins')
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
$d="$root\target\basis"
$dest=[IO.Path]::GetFullPath($Destination)
$rev='c9891ef68870d5e9e46b4ba73a9d7be960e2a019'
if(!(Test-Path "$d\.git")){
 git init -q $d
 git -C $d remote add origin https://github.com/BinomialLLC/basis_universal.git
 git -C $d sparse-checkout set transcoder zstd
 git -C $d fetch --filter=blob:none --depth=1 origin $rev
 git -C $d checkout -q FETCH_HEAD
}
if((git -C $d rev-parse HEAD) -ne $rev){throw "Unexpected Basis Universal revision"}
New-Item -ItemType Directory -Force $dest | Out-Null
Push-Location "$root\target"
try{
 cl.exe /nologo /O2 /MT /c "$d\zstd\zstddeclib.c"
 if($LASTEXITCODE){throw "zstd failed"}
 cl.exe /nologo /O2 /MT /LD /EHsc /std:c++17 /utf-8 "/I$d\transcoder" "$PSScriptRoot\basis.cpp" "$d\transcoder\basisu_transcoder.cpp" zstddeclib.obj /link "/OUT:$dest\basis.dll"
 if($LASTEXITCODE){throw "basis.dll failed"}
 Copy-Item "$d\LICENSE" "$dest\LICENSE-basis.txt"
 Copy-Item "$d\zstd\LICENSE" "$dest\LICENSE-zstd.txt"
}finally{Pop-Location}
