# SHARillA

[![M01](https://github.com/hutler/SHARillA/actions/workflows/m01.yml/badge.svg)](https://github.com/hutler/SHARillA/actions/workflows/m01.yml)

Командная база знаний для людей и ИИ-агентов. В прототипе M01 локальный владелец создаёт и редактирует страницы Markdown, а привязанный читатель может войти через PSina. Документы остаются на компьютере команды.

**Границы M01.** Служба слушает только 127.0.0.1. Браузер и SHARillA работают на одном компьютере. Есть одна база, один локальный ключ владельца и одна необязательная привязка читателя. Сетевое развёртывание, отдельные пространства, MCP и права на отдельные страницы относятся к следующим этапам. Не выставляйте прототип в сеть.

[Архитектура и границы поставки](docs/DESIGN.md) · [Вход через PSina](docs/PSINA.md) · [Контракт HTTP](docs/API.md)

## Запуск

Понадобятся стабильный Rust с Cargo, компилятор C для встроенного SQLite и Node.js 24 или 26 с npm. В Windows подойдёт Visual Studio Build Tools с инструментами C++. Команды выполняются из корня проекта.

```sh
npm ci --prefix web --ignore-scripts
npm run build --prefix web
cargo build --locked
```

После сборки интерфейс встроен в исполняемый файл. При первом запуске получите случайный ключ командой `target/debug/sharilla --generate-key`. Сохраните его в менеджере паролей. Запускайте генерацию в приватном терминале без записи вывода.

**Windows PowerShell**

```powershell
$env:SHARILLA_OWNER_KEY = Read-Host -MaskInput 'Ключ владельца'
.\target\debug\sharilla.exe --db .\sharilla.db
```

Для Windows PowerShell 5.1 вместо первой строки используйте `$env:SHARILLA_OWNER_KEY = (Get-Credential -UserName owner -Message 'Введите ключ в поле пароля').GetNetworkCredential().Password`.

**Linux · Bash**

```bash
read -rs -p 'Ключ владельца: ' SHARILLA_OWNER_KEY
export SHARILLA_OWNER_KEY
./target/debug/sharilla --db ./sharilla.db
```

Откройте напечатанный адрес, введите тот же ключ и нажмите «Войти». Для постоянного порта добавьте `--port 8431`. После перезапуска укажите прежний путь к базе. Файл SQLite содержит открытый текст. Храните его в каталоге с доступом только для владельца службы. Сам ключ служит для HTTP-доступа и задаётся при каждом запуске. Для смены ключа перезапустите процесс с новым значением.

## Проверки

После сборки запустите `cargo test --locked` и `npm test --prefix web`. Браузерный тест использует установленный Chrome. Без `PSINA_LAB` проверяется автономный режим, а интеграционная проверка помечается как пропущенная. В [GitHub Actions](.github/workflows/m01.yml) выполняются обе проверки с отдельной копией PSina.

## Лицензия

[MIT + No Capture, MITNC-1.1](LICENSE) · `LicenseRef-MITNC-1.1`. Исходники доступны на условиях этой лицензии. [Шаблон The Shop](https://github.com/the-shop/mitnc/blob/8dea197056e82416279401cd7223d6ff8ad0f198/LICENSE).
