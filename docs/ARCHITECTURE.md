# Архитектура

## Главный инвариант

**Знание не может стать «проверенным» без инструментального доказательства.**

Вся система построена вокруг этого. Типы в `cortex-core` делают нарушение
инварианта неудобным, а интерфейс — заметным:

```
KnowledgeUnit {
    status:     hypothesis | inferred | verified | unknown
    confidence: speculative | low | medium | high | certain
    provenance: { origin, locator, content_hash, fetched_at, tool }
}
```

- `hypothesis` — сообщение модели или недоказанный факт;
- `inferred` — выведено из чего-то, что само имеет источник;
- `verified` — только после того, как инструмент дал результат
  (`Evidence::test_run(..., passed: true)`).

`Step::add_evidence` — единственное место, где шаг переходит в `verified`, и он
смотрит на `Evidence.passed`. Модель не может объявить шаг выполненным: парсер
плна отвергает поле `status` от модели (`validation::step_from_json`).

## Слои

```
     APK WebView ──┐
                   │  HTTP/JSON
        CLI ───────┼── cortex-server
            |      │
   +--------+------+--+---------+
   |        |         |         |
ingest   planner    model     store
   |        |         |         |
   +--------+---------+---------+
                      |
                 cortex-core   <- типы и инварианты
```

Зависимости строго однонаправленные: `core` не знает ни о ком; `store`, `model`
зависят только от `core`; `ingest` — от `core` и `store`; `planner` — от всех
трёх; `server` — от тех же, что CLI; `cli` — от всех, включая `server`.
Телефонный APK зависит только от HTTP-сервера: в нём нет ни модели, ни памяти.

### cortex-core

Без единой внешней зависимости. JSON-парсер, SHA-256, время, идентификаторы,
типы предметной области. Всё, что нужно системе, реализовано здесь с нуля —
проект собирается офлайн на голом Rust.

### cortex-store

Память проекта в `<project>/.cortex/`:

| файл | содержимое |
|---|---|
| `project.json` | проект, имя, корень |
| `units.jsonl` | знания (append-only, последняя версия id побеждает) |
| `tasks.jsonl` | задачи с шагами и evidence |
| `audit.jsonl` | хэш-цепочка всех изменений |
| `index.json` | кэш BM25-индекса (перестраивается при несовпадении) |

Дедупликация — по `sha256(content)`. Поиск — BM25 по заголовку, телу и тегам.
Память не ограничена контекстным окном: в промпт попадает только top-k.

Аудит — цепочка `hash = sha256(seq|ts|action|actor|detail|prev_hash)`.
`Store::verify()` пересчитывает её целиком; `cortex audit verify` делает это с
клиента.

### cortex-model

```rust
pub trait Runtime: Send + Sync {
    fn complete(&self, req: &CompletionRequest) -> Result<Completion>;
    fn name(&self) -> &str;
    fn context_window(&self) -> usize;
}
```

Реализации:

- `NativeRuntime` — **наша** GPT на чистом Rust, веса в `*.cortexnet`. Это
  продукт и телефонный путь. Обучение — next-byte на тексте из памяти;
- `LocalRuntime` — необязательный HTTP к llama.cpp или Ollama на localhost.
  Это не наша сеть;
- `FixtureRuntime` — заранее заданные ответы; на нём прогоняется логика без
  весов.

Конфигурация — `cortex.json`. Смена модели = правка конфига.

`http.rs` — HTTP/1.1 клиент на `TcpStream` (без TLS, только localhost).
`structured.rs` — извлечение сбалансированного JSON из ответа модели; если модели
обёрнула его в прозу — извлекаем, если не JSON — возвращаем «нераспознано», и
вызывающий обязан трактовать это как `unknown`.

### cortex-ingest

`curl` (system) → возможно `html_to_text` → `chunk_text` (абзацы + перекрытие) →
`sha256` → `put_unit`. Для репозиториев: `git clone --depth 1` → `commit` →
обход файлов → юниты с локатором `url@commit:path`.

### cortex-planner

- `plan(goal)` — модель возвращает JSON-дерево → `validation` → `Task`.
- `StepExecutor::run_step` — предложение (модель) → `verify_commands` →
  `Evidence::test_run` → статус шага.
- `SelfModifier` — запись файлов → верификация → `git commit`, либо
  `git reset --hard` к исходному коммиту. Грязное дерево отказ.

### cortex-server

Один процесс отдаёт JSON API и мобильный UI. Bind по умолчанию — loopback;
широкий адрес без токена сервер отказывается поднимать. `/api/v1/health` и
статика UI публичны, остальное при заданном токене требует
`Authorization: Bearer`. Файлы из `.cortex-mobile/webui/` перекрывают UI,
вшитый в бинарник: интерфейс на телефоне обновляется без переустановки APK.
Обновления — манифест с SHA-256 и размером, staging, атомарный rename, `.bak`
для отката. Подробности: [MOBILE.md](MOBILE.md).

## Поток данных

```
ссылка/репозиторий/файл/текст
        |
        v
   chunk + sha256 ──> KnowledgeUnit(status=hypothesis, provenance=...)
        |
        v
   units.jsonl + BM25 index + audit
        |
        v
   search(top-k) ──> Prompt(context с цитатами) ──> Runtime
        |                                               |
        |                                               v
        |                                    Completion (raw сохраняется)
        v                                               v
   Task/Step ← validation ← structured JSON ←──┘
        |
        v
   verify_commands -> Evidence{passed} -> verified/failed
```

## Почему ноль зависимостей

Требование «полностью локально, без обязательных облачных API» в среде без
доступа к crates.io означает, что всё нужное должно либо уже быть в
стандартной библиотеке, либо быть написано здесь. Это же даёт предсказуемую
сборку: `cargo build --offline` работает всегда. Криптография (SHA-256), JSON и HTTP-клиент написаны с нуля и покрыты тестами
на эталонных векторах.
