# SHARillA

[![SHARillA CI](https://github.com/hutler/SHARillA/actions/workflows/m01.yml/badge.svg)](https://github.com/hutler/SHARillA/actions/workflows/m01.yml)

Командная база знаний для людей и ИИ-агентов. В M08 появились [SDK расширений](docs/EXTENSIONS.md) и отключаемый [мост POTaskUHA](docs/POTASK.md). Связать задачу с текущей или закреплённой ревизией можно из статьи в SHARillA и из задачи в POTaskUHA. В [профиле L2](docs/T155.md) агент предлагает правку, а другой участник сравнивает версии и принимает решение. Редактор поддерживает визуальный режим, Markdown и разделённый просмотр. Личные черновики сохраняются на сервере. Перед публикацией можно сравнить изменения с текущей ревизией. Поиск, обратные ссылки и карточки страниц учитывают текущие права. Для автономного запуска достаточно SQLite. PostgreSQL и вход через PSina подключаются по желанию.

**[Сервер для локальной сети](docs/SERVER.md)** принимает HTTPS на явно заданном частном адресе. Для команды достаточно SQLite и локальных пользователей. Для входа через PSina предусмотрен отдельный веб-клиент. По умолчанию сохраняется локальный режим на 127.0.0.1.

[Вложения](docs/FILES.md) · [Редактор и черновики](docs/EDITOR.md) · [Разделы, ревизии и карточки](docs/DOCUMENTS.md) · [Поиск и ссылки](docs/SEARCH.md) · [SQLite и PostgreSQL](docs/STORAGE.md)

[Локальные пользователи и права](docs/ACCESS.md) · [Вход через PSina](docs/PSINA.md) · [Контракт HTTP](docs/API.md)

[ТЗ и приёмка](docs/DESIGN.md) · [SDK расширений](docs/EXTENSIONS.md) · [Проект досок](docs/BOARDS.md) · [Интеграции](docs/INTEGRATIONS.md)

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

Откройте напечатанный адрес, введите тот же ключ и нажмите «Войти». Для постоянного порта добавьте `--port 8431`. После перезапуска укажите прежний путь к базе. Локальные вложения хранятся отдельно, по умолчанию в `./sharilla.db.files` для этого примера. [Сохраняйте каталог вместе с базой](docs/STORAGE.md). Файл SQLite содержит открытый текст. Храните его в каталоге с доступом только для владельца службы. Сам ключ служит для HTTP-доступа и задаётся при каждом запуске. Для смены ключа перезапустите процесс с новым значением.

## Первые пользователи

Войдите как владелец, откройте **Управление доступом → Люди** и создайте участника. В разделе **Группы** создайте группу с правом чтения или редактирования и добавьте участника. В другом окне выберите **По логину**. Для оператора вместо группы используйте раздел **Временный доступ**. [Пользователи и группы](docs/ACCESS.md).

В «Общем» изначально разрешены все группы и привязанный читатель PSina. Для отдельного проекта нажмите **Новое пространство**. Оно закрыто, пока вы не настроите аудиторию. [Дерево, перенос, архив и обновление с M01 или M02](docs/SPACES.md).

## Проверки

После сборки запустите `cargo test --locked` и `npm test --prefix web`. Браузерные тесты используют установленный Chrome. Для теста HTTPS нужен OpenSSL с поддержкой `req -addext` (в Windows по умолчанию из Git for Windows, путь можно передать в `OPENSSL`). Переменная `SHARILLA_TEST_BINARY` позволяет проверить другой собранный исполняемый файл по абсолютному пути. Тесты с отдельной PSina и временными кластерами PostgreSQL требуют соответственно `PSINA_LAB` и `PG_BIN`. Для остальных стендов задайте SHARILLA_EXAMPLE и POTASK_LAB по инструкциям SDK и моста. При отсутствии соответствующей переменной эти проверки пропускаются. В [GitHub Actions](.github/workflows/m01.yml) выполняются все сценарии с отдельной копией PSina на Windows Server 2022 и Ubuntu 24.04.

## Лицензия

Для просмотра PDF используется [PDF.js под лицензией Apache-2.0](docs/licenses/pdfjs-dist.txt). Для сравнения версий используется [diff под лицензией BSD-3-Clause](docs/licenses/diff.txt).

[MIT + No Capture, MITNC-1.1](LICENSE) · `LicenseRef-MITNC-1.1`. Исходники доступны на условиях этой лицензии. [Шаблон The Shop](https://github.com/the-shop/mitnc/blob/8dea197056e82416279401cd7223d6ff8ad0f198/LICENSE).
