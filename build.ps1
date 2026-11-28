# Compila o telinha com Rust (LLVM-MinGW / gnullvm ou MSYS2 MinGW64 / gnu).
# Uso:  .\build.ps1
#
# Requisitos (uma vez):
#   winget install Rustlang.Rustup
#   winget install MartinStorsjo.LLVM-MinGW.UCRT
#   rustup target add x86_64-pc-windows-gnullvm

$clang = Get-ChildItem "$env:LOCALAPPDATA\llvm-mingw", "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Recurse -Filter x86_64-w64-mingw32-clang.exe -ErrorAction SilentlyContinue |
    Select-Object -First 1

if ($clang) {
    $env:Path = "$env:USERPROFILE\.cargo\bin;$($clang.DirectoryName);$env:Path"
    $target = "x86_64-pc-windows-gnullvm"
    cargo build --release
} elseif (Test-Path "C:\msys64\mingw64\bin\x86_64-w64-mingw32-gcc.exe") {
    $env:Path = "$env:USERPROFILE\.cargo\bin;C:\msys64\mingw64\bin;$env:Path"
    $target = "x86_64-pc-windows-gnu"
    cargo +stable-x86_64-pc-windows-gnu build --release --target $target
} else {
    throw "LLVM-MinGW (nem MSYS2 MinGW64) encontrado. Instale com: winget install MartinStorsjo.LLVM-MinGW.UCRT"
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
if ($LASTEXITCODE -eq 0) { Write-Host "`nPronto: $targetDir\$target\release\telinha.exe" -ForegroundColor Green }
exit $LASTEXITCODE
