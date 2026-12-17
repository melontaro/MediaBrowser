param([string]$Version='1.0.0-rc.1',[string]$Library='target\final100')
$ErrorActionPreference='Stop'
if(!(Test-Path "$Library\qa.flag") -or !(Select-String -Path "$Library\scan.log" -Pattern 'rows 100000 indexed hashes 100000')){throw 'Expected a complete test library'}
if((Get-Item "$Library\Data\library.sqlite-wal" -ErrorAction SilentlyContinue).Length){throw 'Close the test library before copying'}
$dir="$pwd\target\startup-$([guid]::NewGuid())"
Expand-Archive "target\packages\MediaBrowser-$Version-portable-x64.zip" $dir
if(!(Test-Path "$dir\portable.flag")){throw 'No portable flag'}
Copy-Item "$Library\Data" $dir -Recurse
$old=$env:MEDIABROWSER_HOME
try {
 $env:MEDIABROWSER_HOME=$null
 foreach($i in 1..5){
  $sw=[Diagnostics.Stopwatch]::StartNew()
  $p=Start-Process -FilePath "$dir\mediabrowser.exe" -PassThru -WindowStyle Hidden
  do{Start-Sleep -Milliseconds 20;$p.Refresh()}while(!$p.HasExited -and $p.MainWindowTitle -ne 'MediaBrowser' -and $sw.ElapsedMilliseconds -lt 30000)
  try{
   if(!$p.MainWindowHandle -or !$p.Responding){throw 'No responsive window'}
   $window=$sw.ElapsedMilliseconds
   while(!(Get-ChildItem "$dir\Cache" -File -Filter '*.png'|Select-Object -First 1)){
    if($p.HasExited -or $sw.ElapsedMilliseconds -gt 15000){throw 'No thumbnail'}
    Start-Sleep -Milliseconds 20
   }
   "ZIP $i window $window ms, cache available $($sw.ElapsedMilliseconds) ms"
   Start-Sleep -Milliseconds 1200
  }finally{
   if(!$p.HasExited -and (!$p.CloseMainWindow() -or !$p.WaitForExit(15000) -or $p.ExitCode)){throw 'Failed to exit normally'}
  }
 }
}finally{$env:MEDIABROWSER_HOME=$old}
