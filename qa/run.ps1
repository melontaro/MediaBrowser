param([Parameter(Mandatory)][ValidateSet('scan','start','soak','filters','verify')]$Mode,[int]$Batches=10,[string]$Label="qa$Batches",[int]$Seconds=1800,[string]$Binary='target\qa-bin\mediabrowser.exe')
$ErrorActionPreference='Stop'
if($Label -notmatch '^[\w-]+$'){throw 'Use an isolated test name'}
$homeDir="$pwd\target\$Label"
if(Test-Path $homeDir){if(!(Test-Path "$homeDir\qa.flag")){throw 'Refusing a non-test folder'}}else{
 New-Item -ItemType Directory $homeDir | Out-Null
 Set-Content "$homeDir\qa.flag" 'QA'
}
$before=@($env:MEDIABROWSER_HOME,$env:MB_QA_MODE,$env:MB_BATCHES,$env:MB_DURATION)
try{
$env:MEDIABROWSER_HOME=$homeDir
$env:MB_QA_MODE=$Mode
$env:MB_BATCHES=$Batches
$env:MB_DURATION=$Seconds
$logs="$homeDir\trace.txt"
Set-Content $logs ''
$start=[Diagnostics.Stopwatch]::StartNew()
$p=Start-Process $Binary -PassThru -WindowStyle Hidden -RedirectStandardError "$homeDir\err.log"
$ready=$false
while(!$p.HasExited){
 if(!$ready -and (Test-Path $logs) -and (Get-Content $logs -First 1) -match '^READY'){
  $ready=$true
  Add-Content "$homeDir\$Mode-timing.txt" "$($start.ElapsedMilliseconds) ms"
 }
 if($Mode -eq 'soak' -and $ready){
  $p.Refresh()
  $gpu=Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -Filter "Name LIKE 'pid_$($p.Id)_%'" -ErrorAction SilentlyContinue
  $mem=($gpu | Measure-Object DedicatedUsage -Sum).Sum
  $shared=($gpu | Measure-Object SharedUsage -Sum).Sum
  [PSCustomObject]@{Seconds=$start.Elapsed.TotalSeconds;WorkingSet=$p.WorkingSet64;PrivateBytes=$p.PrivateMemorySize64;PeakWorkingSet=$p.PeakWorkingSet64;CPU=$p.CPU;Dedicated=$mem;Shared=$shared;Responding=$p.Responding} | Export-Csv "$homeDir\metrics.csv" -Append
  Start-Sleep -Seconds 10
 }else{Start-Sleep -Milliseconds 20}
 if($start.Elapsed.TotalSeconds -gt ($Seconds+300)){throw "Exceeded test duration: $($p.Id)"}
}
Get-Content $logs -Tail 4
if($p.ExitCode -ne 0 -or !(Select-String -Path $logs -Pattern "^DONE (startup|scan|soak|filters|verify)$")){Get-Content "$homeDir\err.log" -Tail 10;throw "Failed with $($p.ExitCode)"}
Copy-Item $logs "$homeDir\$Mode.log" -Force
}finally{
 $env:MEDIABROWSER_HOME,$env:MB_QA_MODE,$env:MB_BATCHES,$env:MB_DURATION=$before
}

