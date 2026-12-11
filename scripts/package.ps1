# 一键本地校验、编译 Release 单文件并打包为便携版 ZIP
$ErrorActionPreference = "Stop"

Write-Host "==> 1/4 检查代码格式..." -ForegroundColor Cyan
cargo fmt --all -- --check

Write-Host "==> 2/4 执行 Clippy 静态检查..." -ForegroundColor Cyan
cargo clippy --workspace --all-targets -- -D warnings

Write-Host "==> 3/4 运行全部单元测试..." -ForegroundColor Cyan
cargo test --workspace

Write-Host "==> 4/4 编译 Release 并打包..." -ForegroundColor Cyan
cargo build --release

New-Item -ItemType Directory -Force -Path dist | Out-Null
Copy-Item target/release/rustpin.exe dist/rustpin.exe -Force
$zipPath = "dist/RustPin-windows-x64.zip"
Compress-Archive -Path dist/rustpin.exe -DestinationPath $zipPath -Force

$sizeKb = [Math]::Round((Get-Item dist/rustpin.exe).Length / 1KB, 1)
Write-Host "打包完成: $zipPath (rustpin.exe = $sizeKb KB)" -ForegroundColor Green
