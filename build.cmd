@echo off
rem Builds "WWP Recomp.exe" in this folder. The program itself translates the game, the first time it opens.
cd /d "%~dp0"
where cargo >nul 2>nul || (echo Rust was not found. Install it from https://rustup.rs and run this file again. & pause & exit /b 1)
cargo build --release -p wwp-recomp || (pause & exit /b 1)
copy /y target\release\wwp-recomp.exe "WWP Recomp.exe" >nul && echo Done: "WWP Recomp.exe"
