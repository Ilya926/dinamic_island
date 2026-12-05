@echo off
chcp 65001 >nul
where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust не найден. Установи его: https://rustup.rs
  echo Также нужны "Visual Studio Build Tools" с компонентом "Разработка классических приложений на C++".
  pause
  exit /b 1
)
cargo build --release
if errorlevel 1 (
  echo Сборка не удалась. Скопируй текст ошибки и отправь Claude.
  pause
  exit /b 1
)
copy /Y target\release\dynamic-island.exe DynamicIsland.exe >nul
echo Готово: DynamicIsland.exe
pause
