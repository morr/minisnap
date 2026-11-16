---
name: minisnap-editor
description: Map of the minisnap shot-editor domain (src/editor_window.rs + src/editor/) — the editor window, annotation tools (arrow, rectangle, line, pen, text, callout, blur), selection and hit-testing, composite rendering, edit sessions in tmp with journal-replay undo/redo, crop and resize. Use for tasks about the shot editor window, its tools, element rendering, or edit persistence; not for capture/overlay, output encoding, or the app shell.
---

# Редактор снимков (shot editor)

Один переиспользуемый `NSWindow`: полоса тулбара, карточка с кадром на шахматке, поверх — векторные элементы и рамки кропа/ресайза. Каждая правка — команда, сразу перезаписывающая PNG снимка и журнал сессии в tmp. Норматив — спека `shot-editor`; здесь карта реализации. Границы домена: `src/editor_window.rs`, `src/editor_toolbar.rs`, `src/editor_arrow_tuner.rs`, `src/plates.rs` + `src/editor/{mod,arrow,drag,render,hit_test,session,text}.rs`. Не входит: `app.rs` (shell — запуск окна, хоткеи), `output.rs` (PNG, буфер, листинг — редактор их только вызывает), `capture.rs` (захват, конвертер координат).

Сквозные конвенции — скил `minisnap-architecture`; здесь только их применение.

## Карта модулей

| Модуль | Ответственность |
|---|---|
| `src/editor_window.rs` | окно и канвас `EditorView`: карточка изображения, ввод текста, хром рамки кропа; обработчики мыши тонкие — пересылка в машину; тулбару собирает `ToolbarState` |
| `src/editor_toolbar.rs` | тулбар и хром окна (`ToolbarView` — полоса-панель); вход — `set_state(ToolbarState)`, выход — `ToolbarEvent` через один колбэк (включая `ArrowParam*` от тюнера); чистая редукция `toolbar_state` с юнит-тестами без окна |
| `src/editor_arrow_tuner.rs` | debug-тюнер стрелки под `MINISNAP_ARROW_DEBUG`: наружу — `ToolbarEvent::ArrowParam*` через колбэк того же вида, что у тулбара |
| `src/plates.rs` | общая механика подсвеченных подложек и hover для кнопок тулбара и свотчей палитры |
| `src/editor/mod.rs` | документ: элементы и журнал команд; undo/redo — реплей; одна функция клампов кропа |
| `src/editor/drag.rs` | машина драга — чистый модуль без AppKit: мышь в пикселях на входе, `render_list`, `Command` и сигналы на выходе; четыре семьи состояния — `Drag`, двухфазный коллаут, текст (`TextDraft`), рамка кропа/ресайза; юнит-тесты через interface |
| `src/editor/arrow.rs` | геометрия стрелки-клина: параметризация, силуэт, отрисовка; единственный глобал домена — живые крутилки стрелки |
| `src/editor/render.rs` | чистый композит: рендер элементов, пикселизация блюра, `callout_tail` |
| `src/editor/hit_test.rs` | кто под кликом; силуэт стрелки — из `arrow.rs`, хвост коллаута — из `render.rs` |
| `src/editor/session.rs` | сессии в tmp, автосейв после каждой команды |
| `src/editor/text.rs` | замеры и отрисовка текста (Core Text) |

## Поток данных

1. Открытие: `app::open_editor` → `OpenShot::open`: живая сессия — `original.png` + реплей `commands.json`; без сессии файл сам становится оригиналом нового. Затем `EditorWindow::show_shot` — окно одно, живёт в `AppController.editor`.
2. Правка: мышь → `DragMachine` (`editor/drag.rs`): `pixel_point` → пиксели, `down`/`drag_to`/`up` ведут `Drag`; отрисовка — `render_list`: призрак переноса/тяги замещает элемент на его глубине. mouse-up возвращает `Command` → `OpenShot::apply` → `persist`: `render_composite` → `encode_png_atomic` в файл снимка + перезапись `commands.json` (применённый префикс).
3. Undo/redo: `EditorDoc::undo/redo` двигают границу `applied` и пересобирают состояние реплеем префикса по нетронутому `original()`; обратных операций нет — смещение состояния от журнала невозможно.
4. Выделение: клик → `hit_test::top_hit` → `Hit::Body` (перенос, у текста — правка на месте) или `Hit::End` (тяга конца стрелки/линии/коллаута).
5. Тулбар: канвас пушит `ToolbarState` из `redraw()` (`set_state` — единственный вход); действия возвращаются `ToolbarEvent` через один колбэк — окно применяет их, включая правило переключения инструмента.
6. Ввод текста и коллаут: черновик — `TextDraft` в машине; канва рисует его тем же `draw_element`, что и закоммиченные элементы (Enter замораживает показанное). `NSTextField` — невидимый прокси ввода. Коллаут двухфазный: черновик стрелки (ширина заморожена в mouse-down) → mouse-up переводит в `PendingCallout` + сигнал `BeginText` → живой текст, хвост — `render::callout_tail`; `commit_text` замораживает, пустой ввод сбрасывает фазу. Клавиатурная маршрутизация и field-редактор — [references/window-mechanics.md](references/window-mechanics.md).
7. Кроп/ресайз: рамка — состояние машины (`begin_frame`/`current_frame`/`commit_frame`) → `Command::Crop` или `Command::Resize`; кламп — общий `clamp_crop_rect` (`editor/mod.rs`); смена размера базы вызывает `refit_window`.

## Инварианты и грабли

- Координаты элементов — пиксели кадра (левый верх, Y вниз); `pixel_point`/`pixel_to_view`/`view_scale` — маппинг туда-обратно (им же живёт кегль и допуск ручек). Плотность показа — из маркера `@<n>x` имени файла (`name_density`). Пустоты карточки — шахматка; вне карточки канва не рисует — фон даёт `NSWindow.backgroundColor`.
- Команда применяется к `EditorDoc` до записи на диск; ошибка `persist` идёт в stderr, но не откатывает команду — файл может отстать от состояния окна.
- Пустой ввод при правке существующего текста удаляет элемент; новый элемент после рисования или ввода не выделяется — выделяет клик.
- Маркеры выделения и рамка кропа — графика канваса, каретка — хром field-редактора; в композит ничего из этого не попадает. Маркеры при тяги читают геометрию из `render_list`.
- Черновик рендерится путём зафиксированного элемента: инвариант «`render_list` == то, что заморозит commit» покрыт тестами в `editor/drag.rs`; `apply_cmd::EditText` зажимает якорь выросшего блока (`clamp_text_block`) — реплей воспроизводит сдвиг.
- Блюр не запекает пиксели: `pixelate_full` строит мозаику всего кадра — сетка блоков привязана к началу кадра, область блюра — вырез из неё (`output::crop`), поэтому перенос и ресайз области сетку не трогают. `BlurCache` канваса держит мозаику до смены базы (кроп/ресайз/undo реплеем создают новый объект базы — кеш промахивается и пересобирается раз). У `Blur` нет цвета и толщины — команды перекраски/толщины в журнал не пишутся.
- Слайдер толщины при выделенном штриховом элементе правит его живо; тяга — одна команда (`apply_width`), один undo; пуш из redraw молча ставит ручку на толщину выделенного (`setDoubleValue:` без action, контракт NSSlider) — фантомного `SetWidth` от клика нет.
- Тулбарная полоса — титлбар окна, macOS 26 перехватывает её клики под перетаскивание: окно `setMovable(false)`, слайдер — `NSControl` со своим tracking loop, перенос окна из просмотра — `drag_window_with_mouse`. Детали — [references/window-mechanics.md](references/window-mechanics.md).
- Все пути скрытия окна сходятся в `close` → `windowWillClose:` делегата (`AppController`): красная кнопка и агентский `CloseEditor` — `performClose`; Esc/⌘Q/⌘W в `keyDown:` — прямой `close()`; жёлтая — `miniaturize:`/`performMiniaturize:` → `close()` (закрытие только прячет — `releasedWhenClosed == false`, `show_shot` поднимает). Хук возвращает агентскую политику активации — скил `minisnap-shell`. Зелёный зум нативный: `Resizable` без бита `FullScreen` (ломается системное скругление углов).
- `Crop` режет кадр и сдвигает все элементы, `Resize` пересэмплирует и масштабирует координаты (толщины и кегль не масштабируются).
- Сессии — `/tmp/.minisnap/<stem>/`: `original.png` + `commands.json`, ретенция по mtime — при создании сессии (`store_original`) и записи журнала (`store_commands`). Ключ — только stem: одинаковые stem из разных папок поделят сессию. Очистка tmp — не ошибка: файл становится новым оригиналом.
- Протяжка короче `MIN_DRAG_PX` — клик: черновик выбрасывается. Правила мышиных сценариев — внутри `DragMachine` (юнит-тесты); новый инструмент — ветка в `down`/`drag_to`/`up` плюс кнопка, не логика в обработчиках канвы. Клампы кропа — одна `clamp_crop_rect`: её зовут и `apply_cmd::Crop`, и `DragMachine::commit_frame`; у рамки поверх клампа свои округление и порог (рамка остаётся поднятой).
- Режим просмотра (`tool = None`) при открытии: протяжка свободного места переносит окно, от элемента/маркера/ручки — тянет; инструмент включается кликом, повторный — возвращает просмотр. Инструмент одноразовый: зафиксированный элемент снимает выбор сам; жест без созданного элемента — инструмент сохраняет.
- Тулбар — отдельный модуль: канва говорит с полосой только через `set_state`/`ToolbarEvent`; плиты общие с палитрой (`plates.rs`). Ряд — `NSStackView` с autolayout и именованными подслоями hover: `setFrame`-фрейминг до добавления ряда обязателен, ховер через `hitTest` и безымянные слои не работают — детали в [references/window-mechanics.md](references/window-mechanics.md).
- Отладка: `MINISNAP_ARROW_DEBUG` — панель тюнера над живыми `arrow::ARROW_PARAMS`; `MINISNAP_DEBUG_OPEN_EDITOR=<path>` — открыть редактор сразу при старте.
- Текст-элемент правится кликом только при активном Text/Callout; текст коллаута — любым. С клавиатуры правка открывается любому текст/коллаут-элементу в выделении (сценарий «Правка текста» спеки): печатный символ без ⌘/Ctrl (`key_opens_text_edit`) открывает поле (`TextTarget::Existing`), заменяя предвыделенный текст.
- `draw_line` держит text matrix контекста identity (явный `CGContextSetTextMatrix` перед проходами): `CTLineDraw` домножает её на CTM, и в общем cached-контексте (agent-скриншот `cacheDisplayInRect`) AppKit-текст соседнего view оставляет матрицу перевёрнутой — глифы канвы вверх ногами (macOS 26). Живой рендер и композит не страдают; врал бы только window-скриншот.

## Ссылки

- Норматив — `openspec/specs/shot-editor/spec.md`.
- Механика: [references/window-mechanics.md](references/window-mechanics.md) (окно, мышь, клавиатура, ввод текста, коллаут, рамка, палитра/слайдер, плитки), [references/render-and-hit.md](references/render-and-hit.md) (стрелка, блюр, текст, хит-тест), [references/doc-and-sessions.md](references/doc-and-sessions.md) (команды, журнал, сессии).
- Сквозные конвенции и карта всех модулей: скил `minisnap-architecture`; `encode_png_atomic`, `copy_to_pasteboard`, `sorted_shots` — скил `minisnap-output`.
