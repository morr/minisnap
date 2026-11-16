# Tasks

## 1. Геометрия

- [x] 1.1 В `capture::geometry` добавить `display_point_to_sckit(point, display_height_pt, display_frame_sckit)` с юнит-тестами (флип + оффсет origin; точка на разных высотах) и тестом эквивалентности `point_to_sckit(p, primary_height) == display_point_to_sckit(p, primary_height, фрейм primary-дисплея с нулевым origin)`; в доки `point_to_sckit` — связь с новым примитивом. Проверка: `cargo test` зелёный, новых предупреждений `cargo build` нет.

## 2. Машина выделения

- [x] 2.1 Новый чистый модуль `src/overlay_session.rs`: типы `SelectionSession`, `Phase`, `TargetInfo`, `Outcome`, эффекты событий (по design.md D1–D2), вся логика гвардов и переходов из семи мест текущего кода; объявление в `src/lib.rs` (`#[allow(dead_code)]` до подключения). Проверка: `cargo build` зелёный, `overlay.rs` не тронут.
- [x] 2.2 Юнит-тесты машины по образцу `drag.rs`, каждая ветка текущего поведения: гейты moved/down/up (Dormant/finishing/resolving), moved при resolving продолжает кормить лупу; превью протяжки с клэмпом и пиксельным прямоугольником (сверка с `selection_to_pixel_rect`); граница клик-vs-драг по `CLICK_TOLERANCE_PT`; цикл разрешения (started → Arrived/Pending/ChannelClosed); разрешение после `retarget` завершает режим с прямоугольником клика и TargetInfo новой цели (документирующий тест); Esc/вуаль/смена конфигурации из Idle, Drag и Resolving; идемпотентность завершения; `agent_select` (клэмп, пустой прямоугольник — ошибкa, отказ вне режима); клик без кадра — full-frame и даунгрейд Selected→Cancelled. Проверка: `cargo test` — полный набор зелёный.

## 3. Переподключение overlay.rs

- [ ] 3.1 `OverlayView` держит `SelectionSession` в ivars; `show`/`present_target`/`switch_to_surface` кормят машину (`begin`/`retarget`/`switch_allowed`); `handle_mouse_moved/down/dragged/up`, `poll_resolved_click`, `agent_select`, `finish` становятся тонкими адаптерами (распаковка NSEvent, `SurfaceMap`, спавн потока и `Receiver`, телепортация эффектов в HUD/слои, логи); хак `display_point_to_pixel(…, 1.0)` + оффсет удаляется — точку SCKit считает машина. `SurfaceMap`, `present_target`, HUD и внешний контракт `Overlay` не меняются. Проверка: `cargo test` и `cargo build` зелёные без новых предупреждений; в `overlay.rs` не осталось ручных формул перевода координат (`grep` по арифметике вокруг `geometry::` пуст вне `presentation`).

## 4. Документация

- [ ] 4.1 Док-комментарий поля `scale` в `OverlayOutcome` привести к фактической семантике (`capture::image_scale` кадра, расходится с `backingScaleFactor` на scaled-дисплеях, потребитель — суффикс плотности имени файла). `GLOSSARY.md`: термин «машина выделения (SelectionSession)» в раздел «Захват» рядом с машиной драга. Проверка: `cargo build` зелёный.

## 5. Регресс и доменный скилл

- [ ] 5.1 Полный `cargo test` и `cargo build` (без новых предупреждений) по всему дереву; дифф-обход: поведение наблюдаемо не изменилось (гварды, толеранс, исходы, лог-строки на месте). Обновить доменный скилл `minisnap-capture`: машина выделения (`SelectionSession`), новый примитив геометрии, что осталось во вью. Проверка: скилл описывает новую механику и не описывает уехавшую.
