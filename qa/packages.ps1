# Run from repo root on an idle Windows test account. Never replace an existing install.
param([string]$Version='1.0.0-rc.1',[string]$Baseline='0.1.0',[switch]$PortableOnly)
$ErrorActionPreference='Stop'
$test="$PWD\target\installer-$([guid]::NewGuid())"
New-Item -ItemType Directory $test | Out-Null
"Test directory $test"
$installed="$env:LOCALAPPDATA\MediaBrowserApp"
$link=Join-Path ([Environment]::GetFolderPath('Programs')) 'MediaBrowser.lnk'
$key='HKCU:\Software\MediaBrowser\Installer'
if(!$PortableOnly){$msi=(Resolve-Path "target/packages/MediaBrowser-$Version-x64.msi").Path}
$originalHome=$env:MEDIABROWSER_HOME
$portable="$test\portable"
Expand-Archive "target/packages/MediaBrowser-$Version-portable-x64.zip" $portable
$payload=Get-ChildItem $portable -Recurse -File | Where-Object Name -ne 'portable.flag'
if($payload.Count -ne 15 -or !(Test-Path "$portable\portable.flag")){throw 'Unexpected ZIP contents'}
$media="$test\Keep.png"
Copy-Item target/fixtures/pattern.png $media
$digest=(Get-FileHash $media).Hash
if(!('BrowserTestSql' -as [type])){
 Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class BrowserTestSql {
 [DllImport("winsqlite3.dll",CharSet=CharSet.Unicode,ExactSpelling=true)] public static extern int sqlite3_open16(string path,out IntPtr db);
 [DllImport("winsqlite3.dll",ExactSpelling=true)] public static extern int sqlite3_exec(IntPtr db,[MarshalAs(UnmanagedType.LPUTF8Str)] string sql,IntPtr cb,IntPtr arg,IntPtr err);
 [DllImport("winsqlite3.dll")] public static extern int sqlite3_close(IntPtr db);
}
'@
}
function Invoke-TestSql([string]$sql) {
 $db=[IntPtr]::Zero
 $file="$data\Data\library.sqlite"
 if(!(Test-Path $file) -or [BrowserTestSql]::sqlite3_open16($file,[ref]$db)){throw "Missing DB $file"}
 try{
  $z=[IntPtr]::Zero
  $code=[BrowserTestSql]::sqlite3_exec($db,"CREATE TEMP TABLE assertion(x INTEGER CHECK(x=1)); $sql",$z,$z,$z)
  if($code){throw "SQL test $code failed $sql"}
 }finally{$null=[BrowserTestSql]::sqlite3_close($db)}
}
function Add-Fixture([switch]$Legacy) {
 $path=$media.Replace("'","''")
 if($Legacy){
 Invoke-TestSql "INSERT INTO media(path,kind,stamp,ver,cats,tags) VALUES('$path','图片',0,'','角色/示例','review,blue');"
 }else{
 Invoke-TestSql "INSERT INTO media(path,kind,stamp,ver,tags) VALUES('$path','图片',0,'','review,blue');
 INSERT INTO categories(name) VALUES('角色');
 INSERT INTO categories(parent_id,name) VALUES(last_insert_rowid(),'示例');
 INSERT INTO media_category VALUES('$path',last_insert_rowid());"
 }
}
function Assert-Saved {
 if((Get-FileHash $media).Hash -ne $digest){throw 'Source changed'}
 Invoke-TestSql "INSERT INTO assertion SELECT count(*) FROM media m JOIN media_category link ON m.path=link.path JOIN categories c ON link.category_id=c.id JOIN categories p ON c.parent_id=p.id WHERE p.name='角色' AND c.name='示例' AND m.tags='review,blue'; INSERT INTO assertion SELECT count(*) FROM pragma_table_info('media') WHERE name='file_id'; INSERT INTO assertion SELECT count(*) FROM pragma_integrity_check WHERE integrity_check='ok';"
 if(!(Test-Path "$data\Data\ui.ron")){throw 'No layout saved'}
 'Database schema, integrity, tags, categories and source verified'
}
function Test-Launch($dir) {
 $sw=[Diagnostics.Stopwatch]::StartNew()
 $p=Start-Process "$dir\mediabrowser.exe" -WindowStyle Hidden -PassThru
 do{Start-Sleep -Milliseconds 80;$p.Refresh()}while(!$p.HasExited -and $p.MainWindowTitle -ne 'MediaBrowser' -and $sw.ElapsedMilliseconds -lt 30000)
 if(!$p.MainWindowHandle -or !$p.Responding){throw "No responsive window $($p.Id)"}
 "Window $($p.Id) ready $($sw.ElapsedMilliseconds) ms"
 Start-Sleep -Milliseconds 1400
 if(!$p.CloseMainWindow() -or !$p.WaitForExit(15000) -or $p.ExitCode){throw 'Normal shutdown failed'}
}
function Invoke-TestInstaller($action,$package,$step) {
 $p=Start-Process msiexec.exe -ArgumentList "/$action ""$package"" /qn /norestart /L*v ""$test\$step.log""" -WindowStyle Hidden -Wait -PassThru
 "$step exit $($p.ExitCode)"
 if($p.ExitCode){throw "See $test\$step.log"}
}
function Assert-Payload {
 if(!(Test-Path $link) -or !(Test-Path $key) -or (Test-Path "$installed\portable.flag")){throw 'Integration mismatch'}
 foreach($f in $payload){
  $target=$installed+$f.FullName.Substring($portable.Length)
  if((Get-FileHash $target).Hash -ne (Get-FileHash $f.FullName).Hash){throw "Payload mismatch $target"}
 }
 'All 15 installed files matched ZIP'
}
try {
 if(!$PortableOnly){
  foreach($item in $installed,$link,$key,"$env:ProgramFiles\MediaBrowser"){
   if(Test-Path $item){throw "Existing installation $item"}
  }
  foreach($hive in 'HKCU:','HKLM:'){
   if(Get-ItemProperty "$hive\Software\Microsoft\Windows\CurrentVersion\Uninstall\*" | Where-Object DisplayName -eq 'MediaBrowser'){throw 'Existing uninstall entry'}
  }
  $old="$test\prior"
  Expand-Archive "target/packages/MediaBrowser-$Baseline-portable-x64.zip" $old
  & target/wix/candle.exe -nologo -arch x64 "-dMsiVersion=$Baseline" "-dBin=$old" -out "$test\prior.wixobj" packaging/windows.wxs
  if($LASTEXITCODE){throw 'Baseline compile failed'}
  & target/wix/light.exe -nologo -sice:ICE91 -out "$test\prior.msi" "$test\prior.wixobj"
  if($LASTEXITCODE){throw 'Baseline linking failed'}
  foreach($mode in 'upgrade','fresh'){
   $data="$test\$mode"
   $env:MEDIABROWSER_HOME=$data
   $active=$null
   try{
    if($mode -eq 'upgrade'){
     Invoke-TestInstaller i "$test\prior.msi" baseline
     $active="$test\prior.msi"
     Test-Launch $installed
     Invoke-TestSql "INSERT INTO assertion SELECT count(*)=0 FROM pragma_table_info('media') WHERE name='file_id';"
     Add-Fixture -Legacy
    }
    Invoke-TestInstaller i $msi $mode
    $active=$msi
    Assert-Payload
    Test-Launch $installed
    if($mode -eq 'fresh'){Add-Fixture}
    Assert-Saved
   }finally{
    if($active){Invoke-TestInstaller x $active "remove-$mode"}
   }
   if((Test-Path $installed) -or (Test-Path $link) -or (Test-Path $key)){throw 'Uninstall residue'}
   Assert-Saved
  }
 }
 $env:MEDIABROWSER_HOME=$null
 $data=$portable
 Test-Launch $portable
 Add-Fixture
 Test-Launch $portable
 Assert-Saved
 if(!(Get-ChildItem "$portable\Cache" -File)){throw 'Empty cache'}
 $copy="$test\copy"
 Copy-Item $portable $copy -Recurse
 $data=$copy
 Test-Launch $copy
 Assert-Saved
 $bare="$test\bare"
 New-Item -ItemType Directory $bare | Out-Null
 Copy-Item "$portable\mediabrowser.exe","$portable\portable.flag" $bare
 $data=$bare
 Test-Launch $bare
 Add-Fixture
 Test-Launch $bare
 Assert-Saved
 if(!(Get-ChildItem "$bare\Cache" -File)){throw 'No image preview without plugins'}
 'PASS portable, copy, plugin-free'
}finally{$env:MEDIABROWSER_HOME=$originalHome}
