# Глоссарий

Термины, имена которых несут интерфейсный вес: модули и типы из
архитектурных решений. Нормативное поведение продукта — в `openspec/specs/`;
механика доменов — в скилах `.zcode/skills/`.

## Редактор

- **ToolbarView** — objc2-view тулбара и хрома окна редактора
  (`src/editor_toolbar.rs`). Interface: `set_state(ToolbarState)` на входе,
  `ToolbarEvent` на выходе; AppKit-механика (layout, hover, plates, слайдер
  ширины, поповеры) — внутри.
- **ToolbarState** — снимок состояния тулбара единым значением: выбранный
  инструмент, ширина, цвет, доступность undo/redo, метка файла. Считается
  чистой редукцией `toolbar_state` из состояния документа и покрывается
  юнит-тестами без окна.
- **ToolbarEvent** — все события тулбара одним enum'ом: выбран инструмент,
  изменилась ширина, действие (листание, пресет, тюнер). Новые действия
  (undo, save, …) добавляются вариантами в день появления кнопок.
- **plates** — общая механика подсвеченных подложек кнопок и свотчей палитры
  (`src/plates.rs`). Два потребителя: тулбар и палитра цветов.
- **Машина драга (drag machine)** — чистый модуль взаимодействия канвы:
  события мыши в пикселях → превью, `Command` для журнала и фазы коллаута;
  без AppKit-типов в interface. Держит три семьи состояния — тянущийся
  `Drag`, двухфазный коллаут, рамку кропа/ресайза
  (`src/editor/drag.rs`).
- **arrow-модуль** — параметризованная геометрия Monosnap-стрелки:
  `ArrowParams` с глобальными крутилками (`arrow_params`/`set_arrow_params`),
  силуэт `arrow_outline(_with)` и отрисовка `draw_arrow` в
  `src/editor/arrow.rs`. render — чистый
  композит; hit_test берёт геометрию стрелки отсюда.
- **Тюнер стрелки (arrow tuner)** — debug-инструмент под `MINISNAP_ARROW_DEBUG`
  с собственным view-owner'ом: панель крутилок, таблица `ARROW_PARAM_SPECS`,
  промпт (`src/editor_arrow_tuner.rs`).
  События уходят существующими вариантами `ToolbarEvent::ArrowParam*` — шов
  тулбара не меняется.
- **План синхронизации (SyncPlan)** — чистая функция `sync_plan`
  (`src/editor/sync.rs`): из фактов применённой команды (создан ли элемент,
  размер базы до/после, живость выделения) в плоскую структуру решений
  `{ drop_tool, selection: Keep|Clear, refit }`. Исполняется единым входом
  «применить и синхронизировать» на `EditorView`; юнит-тесты покрывают все
  комбинации фактов без окна.
- **Список снимков (ShotList)** — кеш листания ◄/► над папкой сохранения
  (`src/editor/shot_list.rs`): отсортированный листинг и позиция открытого
  снимка; интерфейс `refresh`/`set_current`, `neighbors()`, `page(delta)`,
  листинг внедряется (юнит-тесты без диска). Перечитывается событиями
  приложения — показ снимка, листание, — никогда на перерисовке.
- **Запросы элемента (capability queries)** — impl-блок вопросов «что этот
  элемент умеет и где его геометрия» на `Element`
  (`src/editor/mod.rs`, рядом с мутаторами `shift_element`/`set_endpoint`):
  `is_textlike`, `stroke_width`, `recolorable`, `endpoints`,
  `block_rect` — один exhaustive match на вопрос; потребители (окно,
  тулбар, машина драга) зовут их вместо собственных match-ов по
  `ElementKind`. Новый вид элемента обязан ответить на каждый вопрос —
  компилятор.

## Захват

- **capture::geometry** — единственный конвертер координат (`src/capture.rs`,
  `mod geometry`): переводы между AppKit-пунктами, SCKit-пунктами и пикселями
  изображения идут только его функциями (`display_point_to_pixel`,
  `display_point_to_logical_pixel`, `frame_contains_point`, …); на месте
  вызова допустим лишь оффсет к результату. Инвариант нормативно закреплён
  в спеке `frozen-capture`; карта пространств — в скиле
  `minisnap-architecture`.
- **Презентация цели (target presentation)** — единая процедура показа цели
  оверлея: apply_target, подмена кадра, sampler, veils, fade-in рамки;
  общий путь для `show()` и переключения на другой дисплей
  (`OverlayView::present_target` в `src/overlay.rs`).
- **SurfaceMap** — спаривание поверхностей T0 с экранами (приватный
  `mod presentation` в `src/overlay.rs`); считается один раз за сессию
  оверлея, а не на каждое движение курсора.
- **HUD оверлея** — весь хром над слоем кадра: dim-полосы, лупа, оси, подпись,
  красная рамка с пульсом и FrameSampler за одним interface'ом
  (`struct Hud`: attach/present/update/dim/hide/stop_border_pulse,
  `src/overlay_hud.rs`). Размещение лупы и подписи — чистая функция с
  юнит-тестами; новые HUD-слои не требуют правок present_target.
- **Машина выделения (SelectionSession)** — чистые правила сессии выделения
  оверлея: события мыши в display-local пунктах → фазы `Idle`/`Drag`, ось
  «разрешение клика летит» и исходы `Selected`/`Cancelled` с эффектами для
  вью; без AppKit-типов в interface (`src/overlay_session.rs`).
  Обработчики `OverlayView` — тонкие адаптеры; SurfaceMap и презентация
  цели остаются во вью (`src/overlay.rs`).

## Оболочка

- **Машина рекордера хоткеев** — чистые правила записи комбинации в
  настройках: `Recorder::begin(row)` / `feed(mods, keycode) → FeedOutcome`
  (`Recorded`/`Cancelled`/`Swallowed`/`Passthrough`) без AppKit-типов в
  interface (`src/hotkey_recorder.rs`). Правила (голый Esc отменяет и
  глотает, неизвестный keycode глотается, голая клавиша без модификаторов
  не фиксируется — запись продолжается) покрыты юнит-тестами.
- **PrefsState / PrefsEvent** — шов окна настроек по образцу тулбара:
  внутрь — `set_state(PrefsState)` (комбинации, строка в записи, видимость
  и значения полей), наружу — все действия пользователя одним enum'ом
  `PrefsEvent` через единый колбэк (`src/prefs.rs`). Рекордер и его
  key-монитор живут внутри окна; монитор существует только во время записи.

## Вывод

- **emit_shot** — конвейер эффектов готового снимка одним вызовом:
  `crop → play_shutter → copy_to_pasteboard → save_to_file`, возвращает
  сохранённый путь (`src/output.rs`). Политика follow-up (открыть
  редактор, запустить загрузку) остаётся в `app.rs`.
- **UploadDone** — одноразовый колбэк доклада загрузки
  (`Box<dyn FnOnce(Result<String, String>) + Send>`, `src/upload.rs`):
  трейт `UploadBackend` отчитывается им ровно один раз; обёртка в
  `MainJob::UploadFinished` — в `app.rs::start_upload`. По цепочке ретраев
  колбэк едет в `Mutex<Option<_>>`-ячейке (block2 требует `Fn`-блоков).
