---
name: minisnap-capture
description: Domain map of minisnap's frozen-capture domain — the ScreenCaptureKit T0 snapshot of every display (src/capture.rs) + fullscreen frozen overlay (src/overlay.rs) with the pure selection session machine (src/overlay_session.rs) and its chrome HUD module (src/overlay_hud.rs): region selection, magnifier loupe, click-to-window capture, pulsing red frame, veils over other displays, capture target following the cursor between displays, Esc cancel. Use for tasks touching capture/overlay code or the frozen-capture spec; not shell/hotkeys, output, or editor.
---

# Домен: заморозка кадра и выделение

По хоткею домен фиксирует кадры всех дисплеев и список видимых окон в момент T0 (`src/capture.rs`), показывает кадр дисплея под курсором полноэкранным оверлеем с UI выделения (`src/overlay.rs`; правила сессии выделения — чистая машина `src/overlay_session.rs`, весь хром — `src/overlay_hud.rs`); пока режим активен, цель захвата следует за курсором — перевод его на другой дисплей переключает оверлей на его замороженный кадр. Норматив — спека `frozen-capture`; сквозные конвенции — скил `minisnap-architecture`. Не входит: запуск по хоткею и preflight (`app.rs`, `permission.rs`), кроп и сохранение (`output.rs`).

## Карта модулей

### `src/capture.rs` — снимок момента T0 (фоновый поток)

| Часть | Ответственность |
|---|---|
| выбор дисплея | целевой дисплей — под точкой (SCKit) |
| список окон T0 | видимые окна front-to-back — из оконного сервера (`CGWindowListCopyWindowInfo`), не из SCK |
| снимок | блокирующие вызовы ScreenCaptureKit, все дисплеи подряд в одном потоке; неудавшийся дисплей пропускается, ошибка на целевом — провал захвата |
| `mod geometry` | единственный конвертер координат (инвариант — спека `frozen-capture`) + сопоставление фреймов дисплеев с экранами |

### `src/overlay.rs` — полноэкранный оверлей заморозки

| Часть | Ответственность |
|---|---|
| публичный вход | окно+вью на весь процесс, переиспользуются (`show`/`is_active`/`cancel`) |
| objc2-классы | окно оверлея, вью событий (тонкий адаптер машины), вью вуали |
| состояние | машина сессии `SelectionSession` в ivars вью; кадры T0, пары поверхностей, канал разрешения клика — во вью |
| исходы | машина решает исход; вью прикладывает кадр и скейл → публичный `OverlayOutcome::Selected`/`Cancelled` |
| презентация | общий путь показа и переключения цели (`present_target` через `retarget`, приватный `mod presentation` с `SurfaceMap`) |

### `src/overlay_session.rs` — машина выделения (SelectionSession, чистая)

| Часть | Ответственность |
|---|---|
| фазы | `Dormant` (режим не жив) / `Idle` / `Drag` плюс ось `resolving` — летящее разрешение клика; ~16 эффективных состояний названы и покрыты тестами |
| события | мышь в display-local пунктах (`cursor_moved/down/dragged/up`), вход и переключение (`begin`/`retarget`/`switch_allowed`), `cancel`, `agent_select`, `resolution_poll` |
| решения | клик-vs-драг по толерансу, гварды повторного входа, пиксельные прямоугольники и точка клика — только через `capture::geometry`; исход без кадра даунгрейдится в отмену |

### `src/overlay_hud.rs` — HUD оверлея: весь хром над слоем кадра

| Часть | Ответственность |
|---|---|
| chrome-слои | dim-полосы, лупа (сетка/перекрестие/рамка — sublayer'ы лупы, цепляются только в `Hud::attach`), оси, подпись, рамка с пульсом; один контейнер — второй ребёнок root |
| сэмплер | даунсэмпл кадра до логических пикселей (`FrameSampler`) |
| раскладка лупы | чистая функция с юнит-тестами (`loupe_layout`): клэмп сэмпла, снап к целым пунктам, позиция перекрестия за курсорной ячейкой |

## Поток данных

Вход: `AppController::capture_ready` (гл. поток, тик в `app.rs`) → `Overlay::show(t0, on_done)`. `show` строит `SurfaceMap` один раз за сессию и зовёт `present_target` — единый путь презентации: кадр+скейл цели, `hud.present` (хром, сэмплер, пульс, вуали), установка хрома в позицию курсора — лупа, оси и подпись видны сразу. Масштаб — фактический `capture::image_scale` кадра (кладёт в ivars `apply_target`, не backingScaleFactor пары — на scaled-разрешениях расходятся); им кормятся кроп протяжки, сэмплер лупы и суффикс плотности исхода.

1. `Idle`: `mouseMoved` проходит гейт машины (`pointer_scan_ready` — жив только в Idle, но работает и при летящем разрешении клика), затем смотрит дисплей под курсором (`NSEvent::mouseLocation`; событие приходит key-окну, где бы курсор ни был): чужая пара-экран — `switch_candidate` → `switch_to_surface`; своя — `cursor_moved` (клэмп в машине) → `hud.update` (лупа, оси, подпись).
2. Переключение цели: гвард машины (`switch_allowed` — жив, чужой индекс) плюс пара в `SurfaceMap` (нет пары — отказ с логом); работу делает общий с show `present_target` — правка презентации в одном месте.
3. `Drag`: `mouseDown` → `cursor_down` → `StartDrag`: вью снимает пульс, ставит `hud.dim`; `mouseDragged` — превью из машины (`DragPreview`: прямоугольник, размер в логических пикселях, клэмпнутая точка) → `hud.dim`/`hud.update`; переключений в протяжке нет, оси скрыты.
4. `mouseUp` → `cursor_up`: смещение больше порога — drag: `Finish(Selected)` с пиксельным прямоугольником; иначе клик: `ResolveClick { point_sckit }` (перевод display-local → SCKit — `geometry::display_point_to_sckit` в машине), вью спавнит поток и mpsc (почему — см. грабли); тик зовёт `Overlay::poll_resolved_click` → машина `resolution_poll` → `finish`; до ответа машина глотает down/up. Разрешение — `resolve_click_target` (ниже).
5. Завершение: исход решён машиной (`finish`, идемпотентен, Selected без кадра даунгрейдится в Cancelled); вью делает teardown — вуали `orderOut`, `hud.hide` + `hud.drop_sampler` (десятки МБ), прикладывает кадр и скейл → `OverlayOutcome::Selected { pixel_rect, image, scale }`; окно `orderOut` до колбэка — вывод идёт на открытом рабочем столе.
6. Отмена → `cancel()` машины → `Cancelled`: Esc, клик по вуали (обычно недостижим — `mouseMoved` переключает раньше), смена конфигурации дисплеев — наблюдатели `screenDidChange:` и `screenParamsChanged:` в `app.rs`.

Исход уходит в `app.rs`: `Selected` → `output::crop` → буфер/файл (скейл цели — суффикс `@2x`)/редактор.

## Инварианты и грабли

- Пиксельный размер кадра — только из `CGDisplayMode::pixel_width/height`; `SCDisplay.width` отдаёт пункты — иначе Retina-снимок получится в пунктах.
- Список окон T0 — `cg_visible_windows` (`CGWindowListCopyWindowInfo`): layer 0, есть владелец, on-screen; фреймы и порядок — истина оконного сервера, согласованная с композитором. `SCShareableContent` не годится: устаревшие/фантомные фреймы у окон, менявших размер (winit/bevy-игры), свежие окна отсутствуют минутами. `CGWindowID` общий, поэтому свежий SCK-перезапрос в момент клика даёт `SCWindow` для рендер-проверки.
- Победитель клика — `resolve_click_target`: кандидаты — содержащие точку окна T0 в CG-порядке, каждый рендерится отдельным SCK-скриншотом (без теней), патч в точке сверяется с замороженным кадром. Порог строгий (`PATCH_MATCH_TOLERANCE`): нестрогий ложно совпадал на тёмных плоских участках — терминал «проходил» за игровую сцену. Фолбэки: никто не подтвердился — верхнее содержащее окно; содержащих нет — весь кадр.
- Все переводы координат — только через `capture::geometry`; лупа и подпись координат — логическими пикселями. Клик приходит display-local AppKit, в SCKit-глобальные пункты его переводит машина (`display_point_to_sckit` внутри `cursor_up`); патчи сравниваются в пикселях изображений, точечный перевод — `geometry::frame_point_to_pixel`.
- Спаривание поверхности с экраном — целым фреймом (origin + size) после флипа SCKit→AppKit с допуском (`FRAME_MATCH_TOLERANCE_PT`): по одному размеру два одинаковых монитора неразличимы. `SurfaceMap` строится один раз при `show`, живёт в ivars — `mouseMoved` не трогает `NSScreen`. Поверхность без пары не участвует в переключении — её дисплей остаётся под вуалью до конца режима.
- Переключение цели — только в `Idle` (гвард машины `switch_allowed`; при летящем разрешении клика переключение сознательно живо — ответ завершает режим с прямоугольником клика и кадром новой цели, тест машины это документирует). Повторный вход защищён в трёх местах: `start_capture`, `capture_ready` в `app.rs`, сам `OverlayView::show`. `present_target` через `retarget` сбрасывает фазу в Idle и прячет HUD/dim на обоих путях — оборванная Esc протяжка не протаскивает Drag и dim прошлого дисплея.
- Хром при показе ставится по `NSEvent::mouseLocation`; курсор, улетевший за время захвата на другой дисплей, хрома не получает — лупу поставит первое движение. Локальная точка — вычитание origin фрейма пары-экрана: пространство презентации, не `capture::geometry`.
- Кадры всех дисплеев живут в ivars до `finish()` (~60 МБ на 5K-дисплей); +100–200 мс старта на каждый дисплей — цена мгновенного переключения.
- HUD — один владелец `Hud`: новый HUD-слой требует правок только модуля — `present_target` про состав хрома не знает (жёсткий список для contentsScale — `Hud::apply_contents_scale`; новый слой лупы добавляется и в `attach`, и в этот список). Размер и масштаб экрана запоминаются в `present` — один писатель.
- `FrameSampler`: `ctx`, `buf`, `image` живут вместе — контекст не владеет байтами (они в `Vec`), изображение ссылается на буфер. Лупа читает даунсэмпл, а не T0-кадр (factor = `scale.round()` от image_scale): логические пиксели UI; подпись размеров при drag — тоже логические, хотя спека говорит просто «в пикселях» (известное расхождение). Окно сэмпла нечётное — без клэмпа курсорная ячейка ровно средняя; у края сэмпл клампится к битмапу и перекрестие следует за ячейкой (`cross_position`, per-move `setPosition`, путь с запасом за границами лупы) — всегда отмечает пиксель под курсором. Зум целочисленный — сетка резкая. `buf` продакшн не читает, но обязан жить рядом с `image` — тесты читают напрямую.
- Обновления dim/HUD и подмена кадра — внутри `CATransaction::setDisableActions(true)`: иначе Core Animation анимирует слои — лупа «плывёт» за курсором ~0.25 с, кадр кроссфейдится с прошлым снимком при повторном показе.
- Per-move `Hud::update` не должен заставлять render server перерисовывать слои: оси — фиксированные пути, построенные в `present`; на движение — только `setPosition`. Перестройка путей per-move давала четыре полноэкранных перерендера на кадр — лупа отставала при дешёвом хендлере (p50 ~40 µs): узкое место — render server.
- Клавиатура: borderless окно становится key только из-за override `canBecomeKeyWindow`; активация accessory-приложения — `activateIgnoringOtherApps: true` плюс отложенный `makeKeyAndOrderFront`, иначе Esc молчит до первого клика.
- Оверлей и вуали — на уровне `CGShieldingWindowLevel()`; вуали пересоздаются на каждый `show` и переключение (`rebuild_veils`).
- Клик нельзя разрешать синхронно из mouseUp: завершения SCK не доходят до main-потока, заблокированного ожиданием ответа, — поэтому фоновый поток + mpsc + поллинг тиком. Разделение труда: канал (`Receiver`) и спавн — во вью, флаг ожидания (`resolving`) — в машине; сброс — в `begin`/`finish` машины и в `show()`/`finish()` вью (receiver), иначе хвостовой канал глотает клики нового сеанса. Правила ожидания (down/up глотаются, лупа и переключение цели живут) — тестированные ветки `overlay_session`. Грабля тайминга: клик в первые ~0.2 с может не дойти (mouseUp без `Drag`); в прогонах ждать `overlay: frozen` и ещё ~0.5 с.

## Живая проверка

Драйвер — MCP-канал (`action`/`state`/`log`, см. AGENTS.md). «Клик взял не то окно» — сравнение списков окон CG против SCK: `swift scripts/window_dump.swift [cg|sck]`. Трейс разрешения — `MINISNAP_CLICK_TRACE=1`; исходы (`click: …`) и `overlay:`/`output:` маркеры — в журнале.

## Ссылки

- Спека домена: `openspec/specs/frozen-capture/spec.md`.
- Сквозные конвенции: скил `minisnap-architecture` (`references/conventions.md`).
- Скрипты: `scripts/window_dump.swift`, `scripts/minisnap_drive.swift`.
