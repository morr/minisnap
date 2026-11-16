# Tasks

## 1. Capability-запросы элемента

- [ ] 1.1 В `src/editor/mod.rs` рядом с семейством `shift_element`/`set_endpoint` добавить impl-блок запросов `Element`: `is_textlike`, `stroke_width` (перенос `stroke_width_of`), `recolorable`, `endpoints`, `block_rect` — каждый одним exhaustive match без wildcard. Юнит-тесты: у каждого вида верные ответы (текст/коллаут текстоподобны; у коллаута `stroke_width` — толщина указателя; у Blur `recolorable == false`; точки и след для стрелки, пера, региона, текста). В GLOSSARY.md — термин для блока запросов с адресом. Проверка: `cargo test`, `cargo build` без новых предупреждений.
- [ ] 1.2 Потребители переходят на запросы: `editor_window.rs` — клавиатурная правка текста, агентский ввод текста, «не Blur» в палитре, `stroke_width_of` в правиле ширины и слайдере, `draw_markers` через `endpoints` + `block_rect`; `editor_toolbar.rs` — `stroke_width_of` удалён, редукция зовёт запрос; `editor/drag.rs` — `id_is_textlike` через запрос (`hit_edits_text` и внутренние match-и hit_test/render/draft_is_real не трогаются). Проверка: `cargo test`, `cargo build`; grep не находит `stroke_width_of` и старых match-ов способностей в потребителях.

## 2. Приватный `OpenShot::doc`

- [ ] 2.1 В `src/editor/session.rs` поля `doc` и `shot_path` становятся приватными; добавляются читатели `elements`, `element`, `base`, `next_element_id`, `can_undo`, `can_redo`, `shot_path`. `editor_window.rs` переводится с прямых обращений на читатели; `toolbar_state` (editor_toolbar.rs) берёт плоские входы (`can_undo`, `can_redo`, `Option<&Element>`), её юнит-тесты обновляются без диска; тесты `session.rs` — на читатели, где они есть. Проверка: `cargo test`, `cargo build`; grep по `src/` вне `session.rs` не находит `.doc` и `.shot_path` у `OpenShot`.

## 3. Доменный скиллс проход

- [ ] 3.1 По диффу change'а обновить `minisnap-editor`: где живут capability-запросы (impl-блок в `editor/mod.rs`, один match на вопрос), приватный `doc` с читателями `OpenShot`, флэтнутый вход `toolbar_state`. Остальные домены (capture/output/shell) дифф не трогает — отметить в recap без правок. Проверка: скилл описывает новый адрес запросов и инвариант «мутация только через `OpenShot`, каждый мутатор persist-ит».
