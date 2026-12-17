param([string]$Short='target/final10',[string]$Large='target/final100',[string]$Out='target/results')
$ErrorActionPreference='Stop'
$inv=[Globalization.CultureInfo]::InvariantCulture
$filters=Get-Content "$Large/filters.log" | Where-Object {$_ -match '^FILTER '}|ForEach-Object {
 $p=$_.Split(' ')
 [pscustomobject]@{Trial=[int]$p[1];Milliseconds=[double]::Parse($p[2],$inv);Rows=[int]$p[3]}
}
$timings=Get-Content "$Large/start-timing.txt" | ForEach-Object {[int]($_.Split(' ')[0])}
$sorted=$filters.Milliseconds|Sort-Object
if($timings.Count -ne 5 -or ($timings|Measure-Object -Maximum).Maximum -gt 3000){throw 'Startup target missed or incomplete'}
if($sorted.Count -ne 100 -or $sorted[94] -gt 300){throw 'Filter target missed or incomplete'}
if(!(Select-String -Path "$Large/start.log" -Pattern '^READY 100000 100000')){throw 'Incorrect library'}
foreach($case in @(@($Short,10000),@($Large,100000))){
 $n=$case[1]
 if(!(Select-String -Path "$($case[0])/scan.log" -Pattern "rows $n indexed hashes $n$")){throw "Missing hashes for $n"}
}
$soak=Get-Content "$Short/soak.log"
if($soak[-1] -ne 'DONE soak' -or $soak[-2] -notmatch '^END ([0-9.]+) audio ([0-9.]+) stalls 0 windows 2 rows 10000$'){throw 'Incomplete soak'}
$seconds=[double]::Parse($Matches[1],$inv)
$audio=[double]::Parse($Matches[2],$inv)
if($seconds -lt 1800 -or $audio -lt $seconds*0.98){throw 'Duration target missed'}
$verify=Get-Content "$Short/verify.log"
if($verify[-1] -ne 'DONE verify' -or $verify[-2] -ne 'RESTORED 20 entries'){throw 'Restart failed'}
$metrics=Import-Csv "$Short/metrics.csv"
if($metrics.Count -lt 170 -or ($metrics|Where-Object Responding -ne 'True')){throw 'Insufficient responsive samples'}
function Get-PeakMiB([string]$field){
 $values=$metrics|ForEach-Object {[long]$_.$field}
 [Math]::Round(($values|Measure-Object -Maximum).Maximum/1MB,2)
}
$cache=Get-ChildItem "$Short/Cache" -File|Measure-Object Length -Sum
$report=[ordered]@{
 StartupMs=$timings
 FiltersP95Ms=$sorted[94]
 FiltersMaxMs=$sorted[-1]
 Under300ms=@($sorted|Where-Object {$_ -le 300}).Count
 SoakSeconds=$seconds
 AudioPositionSeconds=$audio
 LastSample=$soak[-3]
 Samples=$metrics.Count
 PeakWorkingSetMiB=Get-PeakMiB PeakWorkingSet
 PeakPrivateMiB=Get-PeakMiB PrivateBytes
 PeakDedicatedMiB=Get-PeakMiB Dedicated
 PeakSharedMiB=Get-PeakMiB Shared
 CacheFiles=$cache.Count
 CacheBytes=$cache.Sum
 Restored=$verify[-2]
}
New-Item -ItemType Directory -Force $Out | Out-Null
$report|ConvertTo-Json |Tee-Object "$Out/results.json"
$filters | Export-Csv "$Out/filters.csv"
Copy-Item "$Short/metrics.csv" "$Out/metrics.csv"
$soak | Set-Content "$Out/soak.txt"
$verify | Set-Content "$Out/verify.txt"
Get-Content "$Short/scan.log","$Large/scan.log","$Large/start.log","$Large/start-timing.txt" |Set-Content "$Out/performance.txt"
