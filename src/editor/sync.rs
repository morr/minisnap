//! The sync plan: what the editor window does after one document command
//! lands. A pure function of the command's derived facts — no window, no
//! AppKit — so the apply-and-sync protocol is unit-tested without either.

/// The selection decision that follows a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    /// The selection (if any) survived: every selected element is alive.
    Keep,
    /// The selection is gone — there was none, or the selected element
    /// died in the command. Clearing is a harmless no-op without one.
    Clear,
}

/// The window-side follow-ups of one applied command, in execution
/// order: selection, tool, refit-or-redraw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncPlan {
    /// The command created an element: the one-shot tool is spent and
    /// returns to viewing mode. Undo/redo honestly report `false`, so a
    /// replayed `AddElement` does not drop the tool.
    pub drop_tool: bool,
    pub selection: Selection,
    /// The base frame size changed (crop/resize, or their undo/redo): the
    /// window refits instead of a plain redraw.
    pub refit: bool,
}

/// Derive the plan from the command's facts: whether it created an
/// element, the base frame size before and after, and whether the
/// selection still points at a live element (a cleared selection counts
/// as not alive — clearing it again is a no-op).
pub fn sync_plan(
    made_element: bool,
    size_before: (usize, usize),
    size_after: (usize, usize),
    selection_alive: bool,
) -> SyncPlan {
    SyncPlan {
        drop_tool: made_element,
        selection: if selection_alive {
            Selection::Keep
        } else {
            Selection::Clear
        },
        refit: size_before != size_after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: (usize, usize) = (640, 400);
    const LARGE: (usize, usize) = (800, 500);

    /// Every combination of the three facts, one row per outcome.
    #[test]
    fn covers_every_combination_of_facts() {
        for made_element in [false, true] {
            for same_size in [false, true] {
                for selection_alive in [false, true] {
                    let plan = sync_plan(
                        made_element,
                        SMALL,
                        if same_size { SMALL } else { LARGE },
                        selection_alive,
                    );
                    assert_eq!(plan.drop_tool, made_element, "made_element={made_element}");
                    assert_eq!(
                        plan.selection,
                        if selection_alive {
                            Selection::Keep
                        } else {
                            Selection::Clear
                        },
                        "selection_alive={selection_alive}"
                    );
                    assert_eq!(plan.refit, !same_size, "same_size={same_size}");
                }
            }
        }
    }

    /// A dead selection is cleared; a live one is kept.
    #[test]
    fn clears_a_dead_selection_and_keeps_a_live_one() {
        assert_eq!(
            sync_plan(false, SMALL, SMALL, false).selection,
            Selection::Clear
        );
        assert_eq!(
            sync_plan(false, SMALL, SMALL, true).selection,
            Selection::Keep
        );
    }

    /// The refit rides the base-size change alone — neither element
    /// creation nor the selection asks for it.
    #[test]
    fn refits_only_on_a_base_size_change() {
        assert!(!sync_plan(true, SMALL, SMALL, true).refit);
        assert!(sync_plan(true, SMALL, LARGE, true).refit);
    }

    /// Only an element creation spends the one-shot tool.
    #[test]
    fn drops_the_tool_only_when_an_element_is_created() {
        assert!(sync_plan(true, SMALL, LARGE, true).drop_tool);
        assert!(!sync_plan(false, SMALL, LARGE, true).drop_tool);
    }
}
