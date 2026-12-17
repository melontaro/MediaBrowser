param([string]$Ffmpeg='target/imageio_ffmpeg/binaries/ffmpeg-win-x86_64-v7.1.exe')
$ErrorActionPreference='Stop'
$dir="$pwd\target\fixtures"
New-Item -ItemType Directory -Force $dir | Out-Null
function New-TestMedia {
 & $Ffmpeg -loglevel error -nostdin -n @args
 if($LASTEXITCODE){throw "Fixture generation failed $args"}
}
foreach($ext in 'jpg','png','webp','gif','bmp','tga','tiff','ico','avif'){
 if(!(Test-Path "$dir/pattern.$ext")){New-TestMedia -f lavfi -i testsrc=size=128x128 '-frames:v' 1 "$dir/pattern.$ext"}
}
foreach($ext in 'aac','aiff','flac','m4a','mp3','ogg','opus','wav','wma'){
 if(!(Test-Path "$dir/tone.$ext")){New-TestMedia -f lavfi -i sine=duration=1 "$dir/tone.$ext"}
}
if(!(Test-Path "$dir/alac.m4a")){New-TestMedia -f lavfi -i sine=duration=1 '-c:a' alac "$dir/alac.m4a"}
if(!(Test-Path "$dir/cover.mp3")){New-TestMedia -i "$dir/tone.mp3" -i "$dir/pattern.jpg" -map 0 -map 1 -c copy -id3v2_version 3 -metadata title=Fixture '-disposition:v' attached_pic "$dir/cover.mp3"}
foreach($ext in 'gif','webp','apng'){
 if(!(Test-Path "$dir/motion.$ext")){New-TestMedia -f lavfi -i testsrc=size=48x48:rate=5:duration=1 "$dir/motion.$ext"}
}
$cur=[IO.File]::ReadAllBytes("$dir/pattern.ico")
$cur[2]=2
$cur[10]=2
$cur[12]=3
[IO.File]::WriteAllBytes("$dir/pattern.cur",$cur)
Set-Content -Encoding ascii "$dir/sample.svg" '<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="16" height="32" fill="#ff0000"/></svg>'
# Photoshop v1 RGB composite with two pixels (red and green), no layers.
[byte[]]$psd=56,66,80,83,0,1,0,0,0,0,0,0,0,3,0,0,0,1,0,0,0,2,0,8,0,3,0,0,0,0,0,0,0,0,0,0,0,0,0,0,255,0,0,255,0,0
[IO.File]::WriteAllBytes("$dir/pattern.psd",$psd)
foreach($format in 0x9274,0x9276,0x9278,0x93b0,0x8058){
 $buf=[IO.MemoryStream]::new()
 $writer=[IO.BinaryWriter]::new($buf)
 $writer.Write([byte[]](171,75,84,88,32,49,49,187,13,10,26,10))
 $raw=$format -eq 0x8058
 $rgb=$format -eq 0x9274
 $size=if($raw){64}elseif($format -eq 0x9274 -or $format -eq 0x9276){8}else{16}
 foreach($n in @(0x04030201,(0x1401*[int]$raw),1,(0x1908*[int]$raw),$format,(0x1908-[int]$rgb),4,4,0,0,1,1,0,$size)){$writer.Write([int]$n)}
 $bytes=[byte[]]::new($size)
 if($format -eq 0x93b0){$bytes=[byte[]](252,253,255,255,255,255,255,255,255,255,0,0,0,0,255,255)}
 if($raw){$bytes[0]=255;$bytes[3]=255}
 $writer.Write($bytes)
 [IO.File]::WriteAllBytes("$dir/tex-$format.ktx",$buf.ToArray())
 $writer.Dispose()
}
foreach($dxgi in 71,74,77,80,83,95,98){
 $size=if($dxgi -in 71,80){8}else{16}
 $dds=[byte[]]::new(148+$size)
 foreach($pair in @{0=0x20534444;4=124;8=0x81007;12=4;16=4;20=$size;28=1;76=32;80=4;84=0x30315844;108=4096;128=$dxgi;132=3;140=1}.GetEnumerator()){
  [BitConverter]::GetBytes([int]$pair.Value).CopyTo($dds,[int]$pair.Key)
 }
 if($dxgi -eq 98){$dds[148]=64}
 [IO.File]::WriteAllBytes("$dir/dxgi-$dxgi.dds",$dds)
}
