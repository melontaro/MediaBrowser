# Windows x64 验收复测

在独立测试账户中，从项目根目录用 PowerShell 7 执行。需要可用的图形和音频设备、Rust MSVC、VS C++ 工具链和 Git。脚本会在 target 中生成 10 万个文件，运行时需保留足够的磁盘空间。使用新的测试目录名，每次都重新创建索引和计时文件。完整包需要相应的 Spine 开发授权。

## 准备样本

```powershell
. ./packaging/dev.ps1
cargo build --locked
./plugins/build.ps1
./native/basis.ps1
git -C target/spine42 sparse-checkout add examples/celestial-circus/export
git -C target/basis sparse-checkout add test_files
./qa/formats.ps1 -Ffmpeg 'C:\Tools\ffmpeg.exe'
Copy-Item target/basis/test_files/kodim01.ktx2,target/basis/test_files/kodim23.ktx2 target/fixtures/
cargo run --locked --release --example fixtures -- target/qa-media
cargo test --locked --release -- --include-ignored --nocapture
```

FFmpeg 需支持 AVIF、libopus、WebP、WMA、Vorbis 等编码。样本只供测试，不进安装包。portable_repair 会通过 subst 临时映射两个空闲盘符，要求工作区路径是 ASCII，结束时解除自己创建的映射。playback_controls 只在应用内静音。测试中断后可用 subst 列出映射并核实归属。仅在一次性测试账户运行安装验收。

## 性能和稳定性

```powershell
. ./packaging/dev.ps1
cargo build --locked --release --features acceptance
New-Item -ItemType Directory target/candidate
Copy-Item target/release/mediabrowser.exe target/candidate/
Copy-Item target/debug/plugins target/candidate/ -Recurse
$exe='target/candidate/mediabrowser.exe'
./qa/run.ps1 scan 100 final100 1800 $exe
1..5 | ForEach-Object { ./qa/run.ps1 start 100 final100 1800 $exe }
./qa/run.ps1 filters 100 final100 1800 $exe
./qa/run.ps1 scan 10 final10 1800 $exe
./qa/run.ps1 soak 10 final10 1800 $exe
./qa/run.ps1 verify 10 final10 1800 $exe
./qa/summarize.ps1
```

工具在 target 下创建 qa.flag 标识的独立库，切勿把个人数据目录标成测试目录。跟踪模式会修改测试库中的分类、标签和哈希。启动首帧、筛选、主线程更新间隔和播放进度由 acceptance 功能记录。每 10 秒从 Windows 进程计数器读取内存、显存和响应状态。若测试异常中断，先保留 trace.txt、metrics.csv、err.log，再检查对应进程。结果写到 target/results。普通交付构建不启用此功能。

## 安装、升级和便携版

```powershell
. ./packaging/dev.ps1
./packaging/package.ps1
./qa/packages.ps1
./qa/portable-start.ps1
```

升级用例需要 target/packages/MediaBrowser-0.1.0-portable-x64.zip 和 WiX 3.14，按当前用户模板封装旧程序。请保留这个旧版压缩包。测试会检查当前账户已有安装痕迹，安装并卸载被测 MSI，隔离应用数据目录，保存 msiexec 详细日志到 target/installer-随机标识。验证原始素材摘要、数据库列、完整性、分类、标签、界面配置、快捷方式、程序目录和安装文件摘要。在未安装过该程序的干净 Windows 虚拟机中，准备相同的 packages、wix、fixtures/pattern.png 以及仓库脚本即可运行安装测试。只有便携包时使用 ./qa/packages.ps1 -PortableOnly。portable-start 另需完整的 final100 扫描结果。

## 仍需人工复核

- 在真实中文输入法候选框中使用左右键和回车，确认搜索或标签输入不会触发导航、播放和窗口关闭。
- 将四个版本的皮肤、插槽、双色着色、预乘透明度、混合模式与 Spine 参考播放器逐帧对照。校验代表性导出文件的色彩、方向和透明度。
- 用可听素材检查音质、换曲和设备切换，使用实际移动硬盘、网络共享与异常拔出复核文件恢复。
- 在无开发工具的干净 Windows 环境跑 MSI 与 ZIP 流程，保留系统版本、日志和签名状态。
