# cortex

**Саморазвивающаяся локальная AI-система для инженерной разработки.**

Коротко: это система, которая помогает проектировать и писать код, помнит всё,
что вы в неё положили, сама разбивает большие задачи на шаги и **доводит каждый
шаг до проверенного результата** — командой, которая либо проходит, либо нет.

Модель — локальная, без обязательных облачных API. Написана на Rust. Не больше
2 ГБ на диске в виде модели.

> **v0.1 — ядро + телефонный слой.** Сейчас в нём есть провенанс, память, поиск,
> планирование, верификация, обратимое самоизменение и телефонный интерфейс
> (локальный HTTP API + WebView-оболочка, обновляется без переустановки APK).
> Многого из задуманного ещё нет (см. [docs/ROADMAP.md](docs/ROADMAP.md)) —
> и это осознанно: сначала качественное ядро, потом развитие.

---

## Принципы, которые встроены в код

| Принцип | Как это реализовано |
|---|---|
| Никаких предположений вместо фактов | у каждого знания есть `status`: `hypothesis` / `inferred` / `verified`. Только `verified` можно подавать как факт. Модель по умолчанию даёт `hypothesis` |
| Происхождение обязательно | у каждого знания `provenance`: источник, локатор, хэш контента, дата, инструмент |
| Оценка достоверности | `confidence` отдельно от статуса: `speculative` … `certain` |
| Память не ограничена контекстом | всё лежит на диске (JSONL), в промпт попадает только ранжированный BM25-срез |
| Модель сменяема | слой `Runtime` + конфиг `cortex.json`. Замена модели — это правка конфига, а не пересборка |
| Самоизменение проверяемо и обратимо | изменение применяется только к чистому git-дереву, проходит верификацию и коммитится; при провале — `git reset --hard` |
| Производительность измеряется тестами | 99 юнит-тестов + сквозной тест; верификация шагов — реальные команды |
| Всё аудируется | журнал аудита — хэш-цепочка; переписать историю незаметно нельзя |

## Быстрый старт

### 1. Поставить Rust (без crates.io и static.rust-lang.org)

```bash
./scripts/install-rust.sh          # -> ~/rust
export PATH="$HOME/rust/bin:$PATH"
```

Скрипт собирает тулчейн из prebuilt-компонент, которые публикуются в npm.
У проекта **ноль внешних зависимостей** — он собирается полностью офлайн.

### 2. Собрать

```bash
cargo build --release --offline
```

### 3. Создать память проекта

```bash
cortex init "my project"
```

Появится `.cortex/` (долговременная память) и `cortex.json` (конфигурация модели).

### 4. Поставить локальную модель в рамках 2 ГБ

```bash
./scripts/setup-model.sh check
./scripts/setup-model.sh download             # Qwen2.5-Coder-1.5B Q8, ~1.6 ГБ
./scripts/setup-model.sh configure
./scripts/setup-model.sh start                # llama-server на 127.0.0.1:8080
```

Проверить, что модель в бюджете и системе видна:

```bash
cortex doctor
```

Модель — это **файл на вашем диске**, а не часть cortex. cortex обращается к ней
по localhost HTTP и никогда не отправляет данные наружу.

## Команды

```bash
# память
cortex ingest url  https://doc.rust-lang.org/book/
cortex ingest repo https://github.com/serde-rs/serde
cortex ingest path ./crates
cortex ingest text "Agreement" "Мы всегда пишем тесты до рефакторинга."
cortex search "borrow checker"
cortex memory stats
cortex memory unverified          # всё, что пока остаётся предположением
cortex audit verify               # проверить хэш-цепочку аудита

# модель
cortex model show
cortex model set backend llama-cpp
cortex model set url  http://127.0.0.1:8080
cortex model set name  qwen2.5-coder:1.5b
cortex model set path  /models/Qwen2.5-Coder-1.5B-Instruct-Q8_0.gguf

# работа
cortex ask "как устроена память?"
cortex plan "Добавить векторный поиск по памяти"
cortex task list
cortex task show <id>
cortex step run <task> <step>     # предложить + проверить
cortex step verify <task> <step>   # только проверка

# самоизменение
cortex self log
cortex self apply proposal.json
cortex self rollback <commit>

# телефон / веб-интерфейс (тот же бинарник)
cortex server                          # http://127.0.0.1:8765
cortex server --bind 0.0.0.0 --token "$CORTEX_TOKEN"
```

С телефона: APK с GitHub Actions уже содержит ядро и поднимает его
на `127.0.0.1:8765` само. Скачать: релиз
[cortex-mobile](https://github.com/Aleksandr-pro/project12/releases/tag/cortex-mobile).
Интерфейс обновляется манифестом без переустановки APK. Подробности:
[docs/MOBILE.md](docs/MOBILE.md).

## Честная разметка

```
$ cortex search "borrow checker"
1. Rust ownership  [1.344]
   kind: fact | status: hypothesis | confidence: high
   [user_input: user | hash 0a77cfcc40a0 | 2026-12-27T19:01:12Z | cortex-ingest]
```

`hypothesis` — это предположение. После того как шаг прошёл команду
верификации, появляется запись `test_run … PASSED`, и только тогда статус
шага становится `verified`. Провалившаяся команда даёт `FAILED` и статус `failed`
— как это было найдено и исправлено в первом же прогоне (см. историю тестов).

## Структура

```
crates/
  cortex-core/     типы: provenance, confidence, status, knowledge, tasks
  cortex-store/    память: JSONL, BM25-индекс, хэш-цепочка аудита
  cortex-model/    слой модели: Runtime trait, llama.cpp/Ollama, fixture
  cortex-ingest/   URL / git / файлы / текст -> чанки -> память
  cortex-planner/  декомпозиция, выполнение шагов, верификация, самоизменение
  cortex-server/   локальный HTTP/JSON API и мобильный веб-интерфейс
  cortex-cli/      интерфейс (включая `cortex server`)
android/           тонкая WebView-оболочка (APK); UI живёт на сервере
scripts/
  install-rust.sh   тулчейн без static.rust-lang.org
  setup-model.sh    локальная модель в бюджете 2 ГБ
docs/
  ARCHITECTURE.md   как это устроено
  ROADMAP.md        куда дальше
  MOBILE.md         телефон, обновления, APK
```

## Тесты

```bash
cargo test --workspace --offline
```

CI (GitHub Actions) на каждый push гоняет тесты и собирает:
`cortex` (linux x64) и `cortex-0.1.0-debug.apk`. Артефакты — во вкладке Actions.

119 тестов: криптография (SHA-256 на эталонных векторах), JSON-парсер,
чанкинг, дедупликация, BM25, хэш-цепочка аудита, HTTP-клиент против настоящего
локального сервера, самоизменение на настоящем git-репозитории (включая
откат при провале), обновления по манифесту (подмена не устанавливается),
JSON API телефона, и сквозной тест всего контура.

## Ограничения v0.1 (честно)

- векторных эмбеддингов нет — только BM25; синонимы ищутся плохо;
- планировщик плоский: подзадачи и зависимости между шагами ещё не реализованы;
- самоизменение требует чистого git-дерева и запускается вручную;
- загрузка URL идёт через системный `curl` (TLS не реализован с нуля);
- модель в тестах подменяется fixture-рантаймом — поведение с реальной моделью
  проверяется отдельно.

Дальше — [docs/ROADMAP.md](docs/ROADMAP.md).
