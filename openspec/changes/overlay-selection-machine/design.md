# Design

## Context

Состояние сессии выделения сегодня живёт в ivars `OverlayView`
(`src/overlay.rs`): `state` (Idle/Drag), `active`, `finishing`,
`resolving` (`Option<Receiver<CGRect>>`), `drag_start`, `mouse` плюс
данные цели (`screen_frame`, `display_frame_sckit`, `scale`,
`image_size_px`, `image`). Правила размазаны по семи местам:
`handle_mouse_moved/down/dragged/up`, `poll_resolved_click`,
`agent_select`, `finish` (+гварды в `show` и `switch_to_surface`).
Проверенное поведение, которое машина обязана воспроизвести:

- движение курсора кормит лупу и ищет переключение цели только в Idle,
  но и при летящем разрешении клика (гварда down/up по `resolving` на
  moved не действует);
- при летящем разрешении клика down/up глотаются; разрешение,
  пришедшее после переключения цели, завершает режим: пиксельный
  прямоугольник клика + кадр и `image_scale` *новой* цели (так работает
  текущий код — фиксируем тестом, не чиним);
- клик-vs-драг: смещение по любой оси строго больше `CLICK_TOLERANCE_PT`;
- клик без кадра (image None — не должно случаться) даёт full-frame
  прямоугольник, а `finish` даунгрейдит Selected→Cancelled с логом;
- `finish` идемпотентен (`finishing` защёлка), сбрасывает `resolving`;
- `agent_select` активен только в живом незафинишенном режиме, клампит
  в границы кадра, пустой результат — ошибкa, не тихий no-op;
- Esc работает из любой фазы (через идемпотентный `finish`).

## Goals / Non-Goals

- Goal: все переходы и гварды сессии — в одном чистом модуле с юнит-тестами
  на каждую ветку матрицы; обработчики NSView — тонкие адаптеры.
- Goal: убить хак «`display_point_to_pixel(…, 1.0)` + оффсет» именованным
  примитивом `capture::geometry::display_point_to_sckit`.
- Non-Goal: менять наблюдаемое поведение (включая край
  «разрешение после переключения цели»), трогать `SurfaceMap`/
  `present_target`/HUD, менять внешний контракт `Overlay::poll_resolved_click`
  и форму `OverlayOutcome`, выносить поток разрешения или канал в машину.

## Decisions

### D1. Машина: `SelectionSession` с явными фазами и двумя защёлками

`src/overlay_session.rs`, тип `SelectionSession`. Состав:

```rust
enum Phase {
    Dormant,                  // режим не активен (вне show…finish)
    Idle,
    Drag { start: CGPoint },  // start — display-local пункты
}

struct TargetInfo {
    display_size_pt: CGSize,   // кадр цели в пунктах (screen_frame.size)
    display_frame_sckit: CGRect,
    scale: f64,                // capture::image_scale кадра
    image_size_px: (usize, usize), // (0, 0) — кадра нет
}
```

Поля: `phase`, `resolving: bool`, `target: usize`, `TargetInfo`.
`active × finishing` схлопываются в `Phase::Dormant` + защёлку `finishing`
внутри решения о завершении: решение о finish принимается внутри одного
события машины (идемпотентность = повторное событие на Dormant/finishing
возвращает `None`), поэтому отдельного наблюдаемого состояния «финиш идёт,
исход ещё не доставлен» у машины нет — телепортация исхода синхронна.

Альтернатива, отвергнута: `Option<SelectionSession>` внутри вью с
ресозданием на каждый show — теряется место для «мягкого» отказа show
(оверблей уже активен) и усложняется retarget.

### D2. События и эффекты: машина решает, вью телепортирует

Каждое событие — метод машины, возвращающий эффект для вью. I/O
(NSEvent-распаковка, `SurfaceMap`, канал, поток, HUD/слои) остаётся во вью.

| Событие | Возвращает |
|---|---|
| `begin()` | `()` — сброс в Idle, снятие `resolving` (вход `show`; TargetInfo приезжает позже, в `retarget`) |
| `pointer_scan_ready()` | `bool` — active ∧ Idle (гейт `mouseMoved`) |
| `cursor_moved(raw)` | `Option<CGPoint>` — клэмп в кадр; `None` вне гейта (курсор машина не хранит — ivar `mouse` во вью оказался write-only и умер с адаптерами) |
| `switch_allowed(index)` | `bool` — active ∧ ¬finishing ∧ index ≠ target |
| `retarget(index, info)` | `()` — сброс Idle, обновление TargetInfo (вход `present_target`) |
| `cursor_down(raw)` | `DownEffect { Ignored, StartDrag }` |
| `cursor_dragged(raw)` | `Option<DragPreview>` — `{ dim_rect, readout_px_logical, point }` |
| `cursor_up(raw)` | `UpEffect { Ignored, Finish(Outcome), ResolveClick { point_sckit } }` |
| `resolution_started()` | `()` — `resolving = true` (вью заспавнила поток) |
| `resolution_poll(r)` | `Option<Outcome>` — `r ∈ {Arrived(CGRect), ChannelClosed}` (пустой poll — не событие машины: вью возвращает receiver в гнездо) |
| `cancel()` | `Option<Outcome>` — Esc / вуаль / смена конфигурации |
| `agent_select(rect)` | `Result<Option<Outcome>, String>` |

`Outcome { Selected { pixel_rect: CGRect }, Cancelled }` — собственный
тип машины; вью оборачивает его в `OverlayOutcome`, прикладывая кадр и
scale (гарантированно имеющиеся при `Selected` — даунгрейд без кадра
машина делает сама, до возврата исхода). Пиксельные переводы внутри
машины — только через `capture::geometry` (`selection_to_pixel_rect`,
новый `display_point_to_sckit`); ручных формул нет (инвариант
`frozen-capture`).

Альтернатива, отвергнута: машина возвращает «команды» над общим
`Effect`-супerset (включая HUD-вызовы) — склеивает чистое ядро с
презентацией и раздувает тесты; вью и так знает, какому событию какой
эффект соответствует.

### D3. Канал разрешения остаётся во вью

`Receiver` и спавн потока — I/O; машина держит только флаг `resolving`
(`resolution_started` / `resolution_poll`). Семантика poll
воспроизводится один в один: `Arrived` → исход (или даунгрейд),
`Pending` → ничего, `ChannelClosed` → снять флаг, ничего не завершать.
Внешний контракт `Overlay::poll_resolved_click` не меняется.

### D4. Примитив `display_point_to_sckit`

```rust
pub fn display_point_to_sckit(
    point: CGPoint,
    display_height_pt: f64,
    display_frame_sckit: CGRect,
) -> CGPoint
```

display-local AppKit-точка → SCKit-глобальная: высота дисплея флипает Y,
origin SCKit-фрейма смещает в глобальное пространство. Единственный
потребитель сегодня — клик-путь оверлея (хак `overlay.rs:983` умирает:
точку `ResolveClick` считает сама машина этим примитивом).
`point_to_sckit` остаётся каноническим глобальным переводом
(`start_capture` в `app.rs` уже ходит через него — ручной математики там
нет, проверено) и документируется как частный случай нового примитива
для primary-дисплея (его SCKit origin — ноль глобального пространства);
связь закрепляется тестом эквивалентности.

### D5. Док поля `scale` — по фактической семантике

Поле передаёт `capture::image_scale` кадра (ширина изображения / ширина
кадра в пунктах), который на scaled-дисплеях расходится с
`backingScaleFactor` дисплея; потребитель — суффикс плотности имени
файла (`output::density_suffix`). Текст комментария `OverlayOutcome`
приводится к этому; расхождение уже честно описано в `apply_target` —
осталось починить док публичного исхода.

## Risks / Trade-offs

- [Дрейф поведения в ~16-состоянийной матрице] → каждый тест машины
  пишется от фактического поведения текущего обработчика (ветка-в-ветку),
  `cargo test` зелёный до и после переподключения; `SurfaceMap`,
  `present_target` и HUD не трогаются.
- [Край «разрешение после переключения цели» выглядит как баг] →
  сознательно сохраняется (change про перестановку); тест документирует
  поведение, починить — отдельный change с решением по спеке.
- [Машина дублирует переводы координат] → запрещено ревью-правилом:
  все переводы через `capture::geometry`, тесты машины сверяются с
  тестами геометрии на тех же входах.

## Migration Plan

Аддитивно: модуль машины + тесты (не подключён) → переподключение
обработчиков одним коммитом → доки/глоссарий → домейн-скилл. Откат —
revert коммитов ветки; живое приложение и бандл не затрагиваются
(проверки — `cargo test`/`cargo build`).

## Open Questions

(нет — край «разрешение после переключения цели» решён как
«сохранить поведение», всё остальное проверено по коду.)
