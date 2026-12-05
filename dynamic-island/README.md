# Dynamic Island для Windows (Rust) v0.2

- Музыка со всех источников: Spotify, Яндекс Музыка, Chrome, Edge, Яндекс Браузер, Firefox и др.
- Сообщения/уведомления с аватарками отправителей (Discord, Telegram, WhatsApp…).
- Несколько окон: новое сообщение или второй плеер открывают ещё одно окно под основным.
- Выбор монитора. Игра / полноэкранное приложение: свернуть или перейти на другой монитор.
- Настройки: иконка в трее (левый клик — окно настроек, правый — меню).

Сборка: `build.bat` (нужен Rust + VS Build Tools) или GitHub Actions (см. .github/workflows/build.yml).
Настройки хранятся в %APPDATA%\DynamicIslandWin\settings.json.
