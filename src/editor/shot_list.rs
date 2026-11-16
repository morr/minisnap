//! The shot list: the editor's leafing cache over the save folder. The
//! listing is re-read on the app's events — a shot shown, a shot paged —
//! never on a redraw, so the folder's I/O stays out of the paint path;
//! folder changes made outside the app surface at the next such event.

use std::path::PathBuf;

use crate::output::sorted_shots;

/// The save folder's shots and the open shot's position in them.
pub struct ShotList {
    dir: PathBuf,
    /// The cached listing, oldest first — the order the leafing follows.
    listing: Vec<PathBuf>,
    /// The open shot's path, if any.
    current: Option<PathBuf>,
}

impl ShotList {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            listing: Vec::new(),
            current: None,
        }
    }

    /// The shot-shown event: re-read the folder and pin the open shot.
    pub fn refresh(&mut self, current: Option<PathBuf>) {
        let listing = sorted_shots(&self.dir);
        self.refresh_with(current, listing);
    }

    /// Track the open shot without re-reading the folder.
    pub fn set_current(&mut self, current: Option<PathBuf>) {
        self.current = current;
    }

    /// Whether either leafing direction has a neighbor, straight from the
    /// cache: `(can_page_prev, can_page_next)`. No current shot, or one
    /// missing from the cached listing (deleted, no folder, empty
    /// folder) — both false.
    pub fn neighbors(&self) -> (bool, bool) {
        match self.current_index() {
            Some(index) => (index > 0, index + 1 < self.listing.len()),
            None => (false, false),
        }
    }

    /// The leafing event: re-read the folder, then step to the neighbor
    /// (`-1` previous, `1` next), which becomes the cached current. The
    /// edges stop the leafing with `None`, as does a current shot the
    /// fresh listing does not know.
    pub fn page(&mut self, delta: isize) -> Option<PathBuf> {
        let listing = sorted_shots(&self.dir);
        self.page_with(delta, listing)
    }

    /// The shot-shown event with the listing injected — the testable core.
    pub(crate) fn refresh_with(&mut self, current: Option<PathBuf>, listing: Vec<PathBuf>) {
        self.listing = listing;
        self.current = current;
    }

    /// The leafing event with the listing injected — the testable core.
    pub(crate) fn page_with(&mut self, delta: isize, listing: Vec<PathBuf>) -> Option<PathBuf> {
        self.listing = listing;
        let index = self.current_index()?;
        let target = (index as isize + delta).clamp(0, self.listing.len() as isize - 1);
        if target == index as isize {
            return None;
        }
        let next = self.listing[target as usize].clone();
        self.current = Some(next.clone());
        Some(next)
    }

    /// The current shot's position in the cached listing.
    fn current_index(&self) -> Option<usize> {
        let current = self.current.as_ref()?;
        self.listing.iter().position(|path| path == current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    /// Page through the injected listing — the tests stay off the disk.
    fn page(list: &mut ShotList, delta: isize, names: &[&str]) -> Option<PathBuf> {
        list.page_with(delta, paths(names))
    }

    /// An empty folder leafs nowhere.
    #[test]
    fn empty_listing_leafs_nowhere() {
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(Some(PathBuf::from("/shots/a.png")), Vec::new());
        assert_eq!(list.neighbors(), (false, false));
        assert_eq!(page(&mut list, 1, &[]), None);
        assert_eq!(page(&mut list, -1, &[]), None);
    }

    /// The single shot has no neighbors in either direction.
    #[test]
    fn a_single_shot_is_both_edges() {
        let names = ["/shots/a.png"];
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(Some(PathBuf::from("/shots/a.png")), paths(&names));
        assert_eq!(list.neighbors(), (false, false));
        assert_eq!(page(&mut list, 1, &names), None);
        assert_eq!(page(&mut list, -1, &names), None);
    }

    /// The edges of a longer list leaf one way only.
    #[test]
    fn the_oldest_and_newest_leaf_inward() {
        let names = ["/shots/a.png", "/shots/b.png", "/shots/c.png"];
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(Some(PathBuf::from("/shots/a.png")), paths(&names));
        assert_eq!(list.neighbors(), (false, true));
        list.set_current(Some(PathBuf::from("/shots/c.png")));
        assert_eq!(list.neighbors(), (true, false));
    }

    /// A shot the listing does not know leafs nowhere.
    #[test]
    fn a_current_missing_from_the_listing_leafs_nowhere() {
        let names = ["/shots/a.png", "/shots/b.png"];
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(Some(PathBuf::from("/shots/gone.png")), paths(&names));
        assert_eq!(list.neighbors(), (false, false));
        assert_eq!(page(&mut list, 1, &names), None);
    }

    /// No open shot at all leafs nowhere.
    #[test]
    fn no_current_shot_leafs_nowhere() {
        let names = ["/shots/a.png", "/shots/b.png"];
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(None, paths(&names));
        assert_eq!(list.neighbors(), (false, false));
        assert_eq!(page(&mut list, 1, &names), None);
    }

    /// Paging steps through the middle of the list and moves the cached
    /// current with it.
    #[test]
    fn paging_steps_and_moves_the_current() {
        let names = ["/shots/a.png", "/shots/b.png", "/shots/c.png"];
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(Some(PathBuf::from("/shots/a.png")), paths(&names));
        assert_eq!(page(&mut list, 1, &names), Some(PathBuf::from("/shots/b.png")));
        assert_eq!(list.neighbors(), (true, true));
        assert_eq!(page(&mut list, 1, &names), Some(PathBuf::from("/shots/c.png")));
        assert_eq!(page(&mut list, 1, &names), None);
        assert_eq!(page(&mut list, -1, &names), Some(PathBuf::from("/shots/b.png")));
        assert_eq!(page(&mut list, -1, &names), Some(PathBuf::from("/shots/a.png")));
        assert_eq!(page(&mut list, -1, &names), None);
    }

    /// The leafing event re-reads the folder: a shot added or removed
    /// outside the app takes part in the next page.
    #[test]
    fn paging_recalculates_the_listing() {
        let mut list = ShotList::new(PathBuf::from("/shots"));
        list.refresh_with(
            Some(PathBuf::from("/shots/a.png")),
            paths(&["/shots/a.png", "/shots/b.png"]),
        );
        // The stale cache pins the current at the newest edge...
        assert_eq!(list.neighbors(), (false, true));
        // ...and the page event learns about the outsider.
        assert_eq!(
            page(
                &mut list,
                1,
                &["/shots/a.png", "/shots/b.png", "/shots/c.png"]
            ),
            Some(PathBuf::from("/shots/b.png"))
        );
        assert_eq!(list.neighbors(), (true, true));
    }
}
