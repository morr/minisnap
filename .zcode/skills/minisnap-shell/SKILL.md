---
name: minisnap-shell
description: minisnap shell domain map — app lifecycle, tray menu and instance identity (app.rs), config with legacy-defaults migration (config.rs), the preferences hotkey-recorder window (prefs.rs), global hotkey registration and polling (hotkeys.rs), Screen Recording permission handling (permission.rs). Use for tasks about app startup, tray menu, instance identity, hotkey registration, config persistence, the Preferences window, or permission dialogs.
---

# Домен shell — оболочка minisnap

Резидентная часть приложения: жизненный цикл (агент без Dock-иконки; пока окно редактора видно — временно Regular с записью в cmd+tab), идентичность экземпляра (метка чекаута), трей-меню, тик-насос событий, конфигурация с миграцией легаси, окно настроек, глобальные хоткеи, разрешение Screen Recording. НЕ входит: захват и оверлей (`src/capture.rs`, `src/overlay.rs`), вывод снимков (`src/output.rs`, `src/sound.rs`), редактор (`src/editor_window.rs`, `src/editor/`). Норматив поведения (состав меню, дефолтные комбинации, сценарии записи и разрешений) — спеки, см. «Ссылки»; здесь карта реализации.

## Карта модулей

| Модуль | Ответственность |
|---|---|
| `src/app.rs` | lifecycle, трей-меню, идентичность экземпляра, маршрутизация действий, тик-насос, диалог разрешения, применение хоткеев (`apply_hotkeys`), диспетчер агентских запросов (`handle_agent`) |
| `src/agent_proto.rs` | типы запросов/ответов agent-канала (serde); общие с MCP-мостом |
| `src/agent_server.rs` | HTTP agent-сервер на `127.0.0.1`: listener-поток, реестр экземпляров, доставка в главный поток |
| `src/logbuf.rs` | кольцевой буфер журнала: макрос `log!` (все бывшие `eprintln!`), чтение с offset |
| `src/hotkey_recorder.rs` | чистая машина рекордера: правила записи комбинации без AppKit, юнит-тесты |
| `src/config.rs` | TOML-конфиг (хоткеи, `save_dir`, `retention`, `agent-server-*`, секция провайдеров `[upload.*]`), дефолты, миграция легаси |
| `src/prefs.rs` | окно настроек: шов как у тулбара — `set_state(PrefsState)` внутрь, `PrefsEvent` наружу через один колбэк; контент-вью `PrefsView` владеет всеми контролами, машиной рекордера и key-монитором; четыре строки-рекордера + раздел загрузки (поля видны только при включённой галочке), UI в коде (без xib) |
| `src/hotkeys.rs` | глобальные хоткеи: регистрация, опрос, конверсии клавишных кодов |
| `src/permission.rs` | Screen Recording (TCC); Accessibility — только для автотестов |

## Поток данных

**Запуск.** `main.rs` → `app::run()`: Accessory → `instance_identity()` (метка чекаута одной строкой в stderr) → `Config::load_or_create()` → `AppController::new`: трей-иконка, меню с инертным заголовком-меткой, `apply_hotkeys` (реестр + пункты меню из одного конфига), подписка на смену дисплеев, запуск тика. Затем `applicationDidFinishLaunching`: `preflight_screen_capture()` — нет разрешения, системный промпт (своего диалога при старте нет). Одноразовый `NSTimer` дёргает `sound::prewarm` (механика звука — домен output).

**Политика активации.** Пока окно редактора видно, приложение временно Regular: в переключателе cmd+tab бывают только Regular-приложения (свойство уровня приложения, не окна — оконных обходов не существует), единственный механизм — рантайм `setActivationPolicy`, а Regular неизбежно приносит Dock-иконку. Синхронизация — `apply_editor_activation_policy`/`sync_activation_policy` (`src/app.rs`); вызовы: в `open_editor` сразу после `show_shot` и до отложенной активации one-shot таймером `editorWindowToFront:` — иначе активация accessory-приложения не поднимает запись в переключателе; и в `windowWillClose:` (контроллер — делегат только окна редактора). Хук стреляет до фактического скрытия — предикат `isVisible()` ещё считает окно видимым, поэтому делегат пинит Accessory напрямую, минуя предикат. Грабля: Dock-иконка после Accessory→Regular появляется с задержкой порядка секунды. Наблюдаемое состояние — `activation_policy` в `/state` (реальная политика, не желаемая). Норматив — спека `tray-app`.

**Тик-насос.** `tick:` — повторяющийся `NSTimer` в common modes: drain `mpsc`-канала `MainJob` (`CaptureReady` → оверлей; `OpenEditor` → при `only_if_visible` и невидимом окне редактора — пропуск со строкой журнала: обычный захват редактор не открывает и не поднимает; тот же предикат видимости, что в агентском `state`; `UploadFinished`; `Agent` → `handle_agent`) и `pending_actions()` → `HotkeyAction`. Пункты меню — второй вход в те же действия. Замыкание `Selected` оверлея в `capture_ready` — тоже только политика оболочки: follow-up после `output::emit_shot` (домен output), самих эффектов (кроп, звук, буфер, сохранение) в `app.rs` нет.

**Agent-канал.** HTTP-сервер (`agent_server.rs`) поднимается при старте, если `agent-server-enabled`: `/ping`, `/state`, `/action`, `/editor`, `/screenshot`, `/log`. Контракт endpoint'ов и MCP-мост (`minisnap-mcp`, инструменты `instances/state/screenshot/action/editor/batch/log`) — норматив в спеке `agent-control`, инструментарий описан в AGENTS.md. Здесь механизм: каждый ответ несёт `AgentIdentity` (pid, exe, метка чекаута, порт) — два живых инстанса различаются проверкой ответа, не осторожностью. Реестр живых экземпляров — файл на процесс `~/Library/Application Support/minisnap/instances/<pid>.json`, мёртвые записи вычищает читающий (pid записи сверяется с pid из ответа).

**Хоткеи.** Регистрация, опрос, рекордер настроек и миграция легаси — [references/hotkeys.md](references/hotkeys.md); норматив — спеки `global-hotkeys` и `preferences`.

**Разрешение.** Каждый `start_capture` делает `preflight_screen_capture()`: нет разрешения → `show_permission_dialog` (модальный NSAlert, «Open System Settings» → `open_screen_recording_settings`), захват не запускается; `applicationDidBecomeActive` re-check'ает и обновляет `permission_granted`.

## Инварианты и грабли

- **Слабые ссылки AppKit компенсируются забыванием.** Таргеты `NSMenuItem` — assign, делегат слабый, поэтому `run()` завершается `std::mem::forget(controller)`; `NSStatusItem` удерживается в `AppIvars` (бар держит items слабо); тикающий `NSTimer` удерживает target — таймер забыт в `schedule_tick`.
- **Модальный цикл диалога разрешения пере-входит в тик** (тик в common modes стреляет внутри `runModal`) — флаг `permission_dialog_visible` защищает от стека диалогов.
- **Проглоченное исключение в обработчике клика клинит тик-таймер навсегда.** AppKit глотает ObjC-исключение из dispatch события: runloop продолжает ждать события (сэмпл показывает невинный `nextEventMatchingMask`), но тик перестаёт стрелять — приложение не рисует, не отвечает, агентский `ping` отдаёт «main thread did not answer in time». Известный источник: `setCustomSpacing` по вью, ещё не добавленному в стек. Лечение — kill по pid + перезапуск бандла.
- **Уснувший дисплей имитирует заклиненный тик — проверь окружение раньше процесса.** App Nap на выключенных/замкнувшихся дисплеях приостанавливает таймеры: тот же «ping timeout», но процесс здоров; сон дисплея между командами агента меняет число экранов и ломает `screencapture -R` («could not create image from rect»). Диагноз: `system_profiler SPDisplaysDataType` дважды с паузой; пробуждение — `caffeinate -u -t 3`. AppKit при отключении дисплея молча переезжает окна на оставшийся экран — фреймы из `/state` устаревают.
- **Шов окна настроек — как у тулбара.** Контроллер не знает устройство контролов: пушит `PrefsState` (`set_state`) и принимает `PrefsEvent` через один колбэк, переданный в `build`. Все контролы, машина рекордера и key-монитор живут в контент-вью `PrefsView`; «Press keys…» рисуется от живого рекордера, а не из снимка; показ/скрытие полей — чисто оконная UI-операция при переключении галочки. Контроллер остаётся владельцем `Config` и единственным писателем.
- **Поля загрузки в prefs сохраняются на каждый keystroke**: делегат полей во вью отдаёт `FieldsChanged` на каждое нажатие, контроллер сравнивает с конфигом и перезаписывает токен/проект/прокси немедленно — правка действует без перезапуска.
- **Активация окна из меню-экшена «не клеится»** (меню ещё трекает): `open_prefs_window`/`open_editor` ставят one-shot `NSTimer` в default modes → `prefsWindowToFront:` / `editorWindowToFront:`.
- **Битый конфиг безопасен**: ошибка парсинга → дефолты в памяти, файл НЕ перезаписывается; нет файла → дефолты + запись.
- **Занятый порт агента не роняет приложение**: bind не удался → явная строка через `log!`, сервер не поднимается, приложение живёт без канала; тихой подмены инстанса нет — клиент сверяет идентичность ответа. Запрос, на который главный поток не ответил, отдаёт клиенту таймаут — listener не зависает.
- **Агентский захват не показывает диалог разрешения**: `agent_capture` проверяет preflight сам и возвращает `rejected` вместо модального NSAlert на экране пользователя. Тот же принцип у `agent_upload`: не настроено/нет снимка/уже в полёте — `rejected` с причиной; диалог не настроенного провайдера остаётся только у кнопки.
- **Иконка трея требует конфигурации**: голый SF Symbol пуст на полупрозрачном меню-баре — нужна `NSImageSymbolConfiguration` + `setTemplate(true)`.
- **Повторный вход в захват запрещён**: `start_capture` игнорирует вызов при активном оверлее; `capture_ready` дропает приехавший T0 при уже активном режиме; `screenParamsChanged:` отменяет активный оверлей.
- **Окна ленивые и переиспользуемые**: `PrefsWindow` и `EditorWindow` создаются при первом использовании и живут до конца процесса; `setReleasedWhenClosed(false)` — закрытие прячет, повторное открытие поднимает то же окно. `open_latest` при пустой папке — молчаливый no-op.
- **Идентичность экземпляра — путь бинарника.** `checkout_label`: путь через `.worktrees/<branch>/` → имя ветки, иначе `main`; обязана согласовываться с тем, что `ps -axo comm` показывает для того же процесса. Поверхности метки: строка в stderr при старте, инертный заголовок меню трея, заголовок prefs-окна. Tooltip иконки не выставляется: macOS не рендерит hover-tooltip у статус-айтема с прикреплённым меню. Пока меню не открыто, иконки неотличимы — метка единственный способ понять, кем зарегистрирован хоткей.
- **Accessibility приложению не нужен** — реальное разрешение одно, Screen Recording. Шорткат Quit — эквивалент пункта меню, не глобальная комбинация: срабатывает при открытом меню, глобальные клавиши остаются у активного приложения.

## Ссылки

- Норматив — спеки: `openspec/specs/tray-app/spec.md` (состав меню, агент без Dock, видимость редактора в cmd+tab), `openspec/specs/global-hotkeys/spec.md`, `openspec/specs/preferences/spec.md`, `openspec/specs/screen-recording-permission/spec.md`, `openspec/specs/agent-control/spec.md`. Скил — карта реализации, не второй источник норматива.
- Сквозные конвенции (потоки, координаты, CGImage, objc2, T0) — скил `minisnap-architecture`.
