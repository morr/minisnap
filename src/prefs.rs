//! Preferences window: four hotkey recorder rows plus the upload section
//! (a provider checkbox with its fields), built in code (no xib).
//!
//! The window is created once and kept by the app controller; reopening
//! from the menu just brings the existing one to the front. The seam is
//! the toolbar's: the controller pushes a `PrefsState` snapshot in
//! (`set_state`) and receives everything the user does as `PrefsEvent`s
//! through the single callback — it never pokes at the individual controls.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSButton, NSControlStateValueOff,
    NSControlStateValueOn, NSControlTextEditingDelegate, NSLayoutAttribute,
    NSLayoutConstraintOrientation, NSStackView, NSStackViewDistribution, NSTextField,
    NSTextFieldDelegate, NSUserInterfaceLayoutOrientation, NSView, NSWindow, NSWindowStyleMask,
    NSEvent, NSEventMask, NSEventType,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSString, NSNotification};

use crate::config::ArtifactsProviderConfig;
use crate::hotkey_recorder::{FeedOutcome, Recorder};
use crate::hotkeys;
use global_hotkey::hotkey::HotKey;

/// Sender tags telling the recorder which hotkey a row edits.
pub const ROW_CAPTURE: isize = 0;
pub const ROW_CAPTURE_EDIT: isize = 1;
pub const ROW_OPEN_LATEST: isize = 2;
pub const ROW_CAPTURE_UPLOAD: isize = 3;

/// Fixed window width; the height follows the visible rows.
const CONTENT_WIDTH: f64 = 380.0;
const CONTENT_MARGIN: f64 = 16.0;
const ROW_SPACING: f64 = 14.0;
/// Window-side height budget of one row. Rows keep their intrinsic size;
/// the budget pads each so nothing clips (the original three-row window
/// was built on the same share).
const ROW_HEIGHT: f64 = 29.0;

/// Which config value one field row edits.
#[derive(Clone, Copy, PartialEq)]
enum FieldKey {
    Token,
    Project,
    Proxy,
}

/// One field row of a provider section: what it shows, what it edits.
struct UploadField {
    key: FieldKey,
    label: &'static str,
    placeholder: &'static str,
}

/// The upload-provider registry: what the upload section shows. A future
/// hosting provider adds an entry here, its config section and a
/// `build_backend` branch; the section rows are built from the entry.
struct UploadProvider {
    title: &'static str,
    fields: &'static [UploadField],
}

const UPLOAD_PROVIDERS: &[UploadProvider] = &[UploadProvider {
    title: "Artifacts",
    fields: &[
        UploadField {
            key: FieldKey::Token,
            label: "Access token",
            placeholder: "paste your artifacts token",
        },
        UploadField {
            key: FieldKey::Project,
            label: "Project",
            placeholder: "project namespace",
        },
        UploadField {
            key: FieldKey::Proxy,
            label: "Proxy",
            placeholder: "http://127.0.0.1:8118",
        },
    ],
}];

/// A snapshot of everything the preferences window displays, pushed as one
/// value (the toolbar seam): the controller computes it from the config
/// and the recorder machine and repaints through `set_state`.
#[derive(Clone, Debug, PartialEq)]
pub struct PrefsState {
    /// Rendered combination shown by each recorder row button.
    pub capture_combo: String,
    pub capture_edit_combo: String,
    pub capture_upload_combo: String,
    pub open_combo: String,
    /// The row currently recording a combination; its button shows the
    /// "Press keys…" prompt instead of its combination.
    pub recording_row: Option<isize>,
    /// Whether the upload provider is enabled; its fields show only then.
    pub upload_enabled: bool,
    pub token: String,
    pub project: String,
    pub proxy: String,
}

/// Everything the user did to the preferences window, reported to the
/// controller through the single callback.
pub enum PrefsEvent {
    /// A recorder row button was clicked; the recording starts in the
    /// window (the machine and its key monitor live here).
    RowClicked(isize),
    /// A row's recording fixed a combination; the recording is over.
    CombinationRecorded { row: isize, hotkey: HotKey },
    /// A row's recording was cancelled with a bare Esc; the previous
    /// combination stays.
    RecordingCancelled(isize),
    /// The upload-section checkbox flipped to `enabled`.
    ProviderToggled(bool),
    /// The upload-section text fields changed (every keystroke), carrying
    /// their current values.
    FieldsChanged {
        token: String,
        project: String,
        proxy: String,
    },
}

/// The controller-side sink for preference events.
type OnEvent = Box<dyn Fn(PrefsEvent)>;

/// Ivars of the preferences content view: the controls it owns plus the
/// event sink.
struct PrefsViewIvars {
    /// The root vertical stack; the section rows are arranged here.
    stack: Retained<NSStackView>,
    /// "Capture Frozen Area" combo button (tag `ROW_CAPTURE`).
    capture_button: Retained<NSButton>,
    /// "Capture and Edit" combo button (tag `ROW_CAPTURE_EDIT`).
    capture_edit_button: Retained<NSButton>,
    /// "Capture and Upload" combo button (tag `ROW_CAPTURE_UPLOAD`).
    capture_upload_button: Retained<NSButton>,
    /// "Open Latest Image" combo button (tag `ROW_OPEN_LATEST`).
    open_button: Retained<NSButton>,
    /// The enable checkbox (switch) of the provider row.
    checkbox: Retained<NSButton>,
    token_field: Retained<NSTextField>,
    project_field: Retained<NSTextField>,
    proxy_field: Retained<NSTextField>,
    /// The field rows; arranged subviews of the stack only while visible.
    field_rows: Vec<Retained<NSStackView>>,
    /// The hotkey recorder machine: which row (if any) is recording a new
    /// combination. The rules live in `hotkey_recorder.rs`.
    recorder: RefCell<Recorder>,
    /// The local key-event monitor, installed for the length of a
    /// recording; absent outside one.
    monitor: RefCell<Option<Retained<AnyObject>>>,
    /// The last pushed snapshot, kept so internal transitions (a row
    /// starting or ending a recording) can repaint the titles from it.
    state: RefCell<Option<PrefsState>>,
    /// The sink for everything the user does to the window.
    on_event: RefCell<Option<OnEvent>>,
}

define_class!(
    /// The content view of the preferences window: owns every control and
    /// the event sink. The row buttons and the checkbox act on the view
    /// itself; the view reports what they mean as `PrefsEvent`s.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PrefsViewIvars]
    struct PrefsView;

    unsafe impl NSObjectProtocol for PrefsView {}

    impl PrefsView {
        #[unsafe(method(rowClicked:))]
        fn __row_clicked(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else { return };
            // SAFETY: the sender is the clicked NSButton; `tag` is the
            // NSView accessor we stamped on the button when building.
            let tag: isize = unsafe { msg_send![sender, tag] };
            if !self.ivars().recorder.borrow_mut().begin(tag) {
                return;
            }
            self.install_key_monitor();
            self.render_titles();
            self.emit(PrefsEvent::RowClicked(tag));
        }

        #[unsafe(method(providerToggled:))]
        fn __provider_toggled(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else { return };
            // SAFETY: the sender is the section's switch NSButton.
            let state: isize = unsafe { msg_send![sender, state] };
            self.emit(PrefsEvent::ProviderToggled(state == NSControlStateValueOn));
        }
    }

    unsafe impl NSControlTextEditingDelegate for PrefsView {
        /// This view is the delegate of the upload-section fields only, so
        /// any text change here is a token/project edit; the values ride
        /// the event, the controller decides what saving means.
        #[unsafe(method(controlTextDidChange:))]
        fn __control_text_did_change(&self, _notification: &NSNotification) {
            self.emit(PrefsEvent::FieldsChanged {
                token: self.ivars().token_field.stringValue().to_string(),
                project: self.ivars().project_field.stringValue().to_string(),
                proxy: self.ivars().proxy_field.stringValue().to_string(),
            });
        }
    }

    unsafe impl NSTextFieldDelegate for PrefsView {}
);

impl PrefsView {
    /// Assemble the view over the already-built controls.
    fn with_controls(mtm: MainThreadMarker, ivars: PrefsViewIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: `init` on NSView lands on `initWithFrame:` with a zero
        // rect; the frame follows the window once the view is its content.
        unsafe { msg_send![super(this), init] }
    }

    fn emit(&self, event: PrefsEvent) {
        if let Some(on_event) = self.ivars().on_event.borrow().as_ref() {
            on_event(event);
        }
    }

    /// Put the local key-event monitor up for a recording. NSEvent unpacking
    /// only: the recording rules live in the `hotkey_recorder` machine.
    fn install_key_monitor(&self) {
        if self.ivars().monitor.borrow().is_some() {
            return;
        }
        let weak = Weak::new(self);
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let Some(view) = weak.load() else {
                return event.as_ptr();
            };
            view.recorded_key_event(event)
        });
        match unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
        } {
            Some(monitor) => {
                self.ivars().monitor.borrow_mut().replace(monitor);
            }
            None => crate::log!("prefs: cannot install the key event monitor"),
        }
    }

    /// Take the monitor down. Runs in the same event-loop cycle as the
    /// keydown that ended the recording — no event slips through after the
    /// outcome (the in-flight one is the one being processed here).
    fn remove_key_monitor(&self) {
        let monitor = self.ivars().monitor.borrow_mut().take();
        if let Some(monitor) = monitor {
            // SAFETY: our Retained keeps the monitor alive past the call;
            // removing it from inside its own handler is fine for the same
            // reason.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }

    /// Local key-event monitor callback. While a row records, the first
    /// keydown fixes the new combination (the event is swallowed); a bare
    /// Esc cancels. Everything passes through untouched when not recording.
    fn recorded_key_event(&self, event: NonNull<NSEvent>) -> *mut NSEvent {
        let pointer = event.as_ptr();
        let event = unsafe { event.as_ref() };
        if event.r#type() != NSEventType::KeyDown {
            return pointer;
        }
        let mods = hotkeys::modifiers_from_flags(event.modifierFlags());
        let keycode = event.keyCode();
        // The borrow must end before the arms run: finishing a recording
        // repaints the row titles.
        let recording_row = self.ivars().recorder.borrow().recording_row();
        let outcome = self.ivars().recorder.borrow_mut().feed(mods, keycode);
        match outcome {
            FeedOutcome::Passthrough => pointer,
            FeedOutcome::Swallowed => {
                // A bare key or an unknown key code: not a combination.
                crate::log!("prefs: key code {keycode:#04x} swallowed, still recording");
                std::ptr::null_mut()
            }
            FeedOutcome::Cancelled => {
                crate::log!("prefs: recording cancelled");
                self.remove_key_monitor();
                self.render_titles();
                if let Some(row) = recording_row {
                    self.emit(PrefsEvent::RecordingCancelled(row));
                }
                std::ptr::null_mut()
            }
            FeedOutcome::Recorded { row, hotkey } => {
                self.remove_key_monitor();
                self.render_titles();
                self.emit(PrefsEvent::CombinationRecorded { row, hotkey });
                std::ptr::null_mut()
            }
        }
    }

    /// Repaint the row buttons from the stored snapshot; the recording row
    /// shows the prompt (the recorder is the live source of that fact).
    fn render_titles(&self) {
        let state_guard = self.ivars().state.borrow();
        let Some(state) = state_guard.as_ref() else {
            return;
        };
        let recording = self.ivars().recorder.borrow().recording_row();
        let title = |row: isize, combo: &str| -> String {
            if recording == Some(row) {
                "Press keys…".to_string()
            } else {
                combo.to_string()
            }
        };
        let ivars = self.ivars();
        ivars.capture_button
            .setTitle(&NSString::from_str(&title(ROW_CAPTURE, &state.capture_combo)));
        ivars.capture_edit_button.setTitle(&NSString::from_str(&title(
            ROW_CAPTURE_EDIT,
            &state.capture_edit_combo,
        )));
        ivars.capture_upload_button.setTitle(&NSString::from_str(&title(
            ROW_CAPTURE_UPLOAD,
            &state.capture_upload_combo,
        )));
        ivars.open_button
            .setTitle(&NSString::from_str(&title(ROW_OPEN_LATEST, &state.open_combo)));
    }

    /// Repaint the controls from the given snapshot: the row titles (the
    /// recording row shows the prompt), the checkbox, the field values and
    /// the field rows' visibility (with the window height refit). The
    /// snapshot is kept for the internal title repaints.
    /// Programmatic setters stay silent — `setState`/`setStringValue` fire
    /// neither the button action nor the text-change delegate — so a push
    /// never echoes back.
    fn set_state(&self, state: &PrefsState) {
        *self.ivars().state.borrow_mut() = Some(state.clone());
        self.render_titles();
        let state_guard = self.ivars().state.borrow();
        let state = state_guard.as_ref().expect("just stored");
        let ivars = self.ivars();
        ivars.checkbox.setState(if state.upload_enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        ivars.token_field.setStringValue(&NSString::from_str(&state.token));
        ivars.project_field.setStringValue(&NSString::from_str(&state.project));
        ivars.proxy_field.setStringValue(&NSString::from_str(&state.proxy));
        self.set_provider_fields_visible(state.upload_enabled);
    }

    /// Reveal or hide the provider field rows and refit the window height.
    fn set_provider_fields_visible(&self, visible: bool) {
        let ivars = self.ivars();
        for field_row in &ivars.field_rows {
            if visible {
                // SAFETY: plain view accessor on the section's own rows.
                if unsafe { field_row.superview() }.is_none() {
                    // Field rows come after the checkbox row; because they
                    // are the last section rows, appending keeps the order.
                    ivars.stack.addArrangedSubview(field_row);
                }
            } else {
                ivars.stack.removeArrangedSubview(field_row);
                // SAFETY: plain view surgery on the section's own rows.
                unsafe { field_row.removeFromSuperview() };
            }
        }
        let count = usize::from(visible) * ivars.field_rows.len();
        if let Some(window) = self.window() {
            window.setContentSize(CGSize::new(CONTENT_WIDTH, content_height(count)));
        }
    }
}

/// Owned pieces of the preferences window. The view behind the window owns
/// the controls; the outside repaints through `set_state` and reads
/// nothing else.
pub struct PrefsWindow {
    pub window: Retained<NSWindow>,
    view: Retained<PrefsView>,
}

impl PrefsWindow {
    /// Repaint the window from the given snapshot.
    pub fn set_state(&self, state: &PrefsState) {
        self.view.set_state(state);
    }
}

/// Window-side content height for the given number of visible field rows.
fn content_height(field_rows: usize) -> f64 {
    // Four recorder rows + one provider checkbox row.
    let rows = 5.0 + field_rows as f64;
    CONTENT_MARGIN * 2.0 + rows * ROW_HEIGHT + (rows - 1.0) * ROW_SPACING
}

/// Non-editable text label for a row title.
fn row_label(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    NSTextField::labelWithString(&NSString::from_str(text), mtm)
}

/// The button that displays (and later records) a hotkey combination.
fn combo_button(mtm: MainThreadMarker, combo: &str, tag: isize) -> Retained<NSButton> {
    // SAFETY: class convenience constructor, no external invariants.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(combo),
            None,
            None,
            mtm,
        )
    };
    button.setTag(tag);
    button
}

/// One settings row: the action title at the leading edge, the combo button
/// at the trailing edge (the label has the low hugging priority, so it
/// absorbs the extra width).
fn row(
    mtm: MainThreadMarker,
    title: &str,
    combo: &str,
    tag: isize,
) -> (Retained<NSStackView>, Retained<NSButton>) {
    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::CenterY);
    row.setDistribution(NSStackViewDistribution::Fill);
    row.setSpacing(12.0);

    let label = row_label(mtm, title);
    label.setContentHuggingPriority_forOrientation(249.0, NSLayoutConstraintOrientation::Horizontal);
    let button = combo_button(mtm, combo, tag);
    row.addArrangedSubview(&label);
    row.addArrangedSubview(&button);
    (row, button)
}

/// A labelled text field row; the field takes the spare width, not the label.
fn field_row(
    mtm: MainThreadMarker,
    label: &str,
    placeholder: &str,
    value: &str,
) -> (Retained<NSStackView>, Retained<NSTextField>) {
    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::CenterY);
    row.setDistribution(NSStackViewDistribution::Fill);
    row.setSpacing(8.0);

    let label = row_label(mtm, label);
    let field = NSTextField::textFieldWithString(&NSString::from_str(value), mtm);
    field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
    field.setContentHuggingPriority_forOrientation(
        100.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
    row.addArrangedSubview(&label);
    row.addArrangedSubview(&field);
    (row, field)
}

/// Build the preferences window with the given rendered combinations and
/// the upload section values. The controls report through `on_event` —
/// the single callback the controller sinks everything the user does
/// through. The window title carries the checkout label of the running
/// instance.
pub(crate) fn build(
    mtm: MainThreadMarker,
    capture_combo: &str,
    capture_edit_combo: &str,
    capture_upload_combo: &str,
    open_combo: &str,
    upload_provider: &ArtifactsProviderConfig,
    checkout_label: &str,
    on_event: impl Fn(PrefsEvent) + 'static,
) -> PrefsWindow {
    let field_rows_visible = usize::from(upload_provider.enabled);
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            CGRect::new(
                CGPoint::ZERO,
                CGSize::new(CONTENT_WIDTH, content_height(field_rows_visible)),
            ),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setTitle(&NSString::from_str(&format!(
        "Preferences — {checkout_label}"
    )));
    // The window lives in the controller for the whole process; closing it
    // only hides it, reopening brings the same window back (spec: no second
    // window is created).
    // SAFETY: plain setter on the freshly created window.
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    window.center();

    // The controls are built before the view that owns them (its ivars
    // carry them), then wired to the view itself: the actions land on the
    // view's `rowClicked:`/`providerToggled:`, the fields' text changes on
    // its `controlTextDidChange:`.
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    // Rows stretch to the full width, so their trailing combo buttons line up.
    stack.setAlignment(NSLayoutAttribute::Width);
    stack.setDistribution(NSStackViewDistribution::GravityAreas);
    stack.setSpacing(ROW_SPACING);

    let (capture_row, capture_button) = row(mtm, "Capture Frozen Area", capture_combo, ROW_CAPTURE);
    let (capture_edit_row, capture_edit_button) =
        row(mtm, "Capture and Edit", capture_edit_combo, ROW_CAPTURE_EDIT);
    let (capture_upload_row, capture_upload_button) =
        row(mtm, "Capture and Upload", capture_upload_combo, ROW_CAPTURE_UPLOAD);
    let (open_row, open_button) = row(mtm, "Open Latest Image", open_combo, ROW_OPEN_LATEST);
    stack.addArrangedSubview(&capture_row);
    stack.addArrangedSubview(&capture_edit_row);
    stack.addArrangedSubview(&capture_upload_row);
    stack.addArrangedSubview(&open_row);

    // The upload section: one checkbox row per registry provider, its
    // field rows under it (arranged only while the checkbox is on).
    let provider = &UPLOAD_PROVIDERS[0];
    // SAFETY: class convenience constructor, no external invariants.
    let checkbox = unsafe {
        NSButton::checkboxWithTitle_target_action(
            &NSString::from_str(provider.title),
            None,
            None,
            mtm,
        )
    };
    checkbox.setState(if upload_provider.enabled {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    stack.addArrangedSubview(&checkbox);

    let mut field_rows = Vec::new();
    let mut token_field = None;
    let mut project_field = None;
    let mut proxy_field = None;
    for field_spec in provider.fields {
        let value = match field_spec.key {
            FieldKey::Token => upload_provider.token.as_str(),
            FieldKey::Project => upload_provider.project.as_str(),
            FieldKey::Proxy => upload_provider.proxy.as_str(),
        };
        let (row_stack, field) = field_row(mtm, field_spec.label, field_spec.placeholder, value);
        match field_spec.key {
            FieldKey::Token => token_field = Some(field.clone()),
            FieldKey::Project => project_field = Some(field.clone()),
            FieldKey::Proxy => proxy_field = Some(field.clone()),
        }
        if upload_provider.enabled {
            stack.addArrangedSubview(&row_stack);
        }
        field_rows.push(row_stack);
    }

    let view = PrefsView::with_controls(
        mtm,
        PrefsViewIvars {
            stack,
            capture_button,
            capture_edit_button,
            capture_upload_button,
            open_button,
            checkbox,
            token_field: token_field.expect("registry must define the token field"),
            project_field: project_field.expect("registry must define the project field"),
            proxy_field: proxy_field.expect("registry must define the proxy field"),
            field_rows,
            recorder: RefCell::new(Recorder::idle()),
            monitor: RefCell::new(None),
            // The build arguments are the first snapshot; a row can start
            // recording before the first controller push lands.
            state: RefCell::new(Some(PrefsState {
                capture_combo: capture_combo.to_string(),
                capture_edit_combo: capture_edit_combo.to_string(),
                capture_upload_combo: capture_upload_combo.to_string(),
                open_combo: open_combo.to_string(),
                recording_row: None,
                upload_enabled: upload_provider.enabled,
                token: upload_provider.token.clone(),
                project: upload_provider.project.clone(),
                proxy: upload_provider.proxy.clone(),
            })),
            on_event: RefCell::new(Some(Box::new(on_event))),
        },
    );

    for button in [
        &view.ivars().capture_button,
        &view.ivars().capture_edit_button,
        &view.ivars().capture_upload_button,
        &view.ivars().open_button,
    ] {
        // SAFETY: target is the view, alive as long as the window (kept by
        // the controller for the process lifetime).
        unsafe {
            button.setTarget(Some(&view));
            button.setAction(Some(sel!(rowClicked:)));
        }
    }
    // SAFETY: see above.
    unsafe {
        view.ivars().checkbox.setTarget(Some(&view));
        view.ivars().checkbox.setAction(Some(sel!(providerToggled:)));
    }
    let delegate = ProtocolObject::from_ref(&*view);
    // SAFETY: the delegate is the view itself, alive with the window.
    unsafe {
        view.ivars().token_field.setDelegate(Some(delegate));
        view.ivars().project_field.setDelegate(Some(delegate));
        view.ivars().proxy_field.setDelegate(Some(delegate));
    }

    // The view is the window's content: its frame follows the content rect.
    window.setContentView(Some(&view));
    let size = view.bounds().size;
    view.ivars().stack.setFrame(CGRect::new(
        CGPoint::new(CONTENT_MARGIN, CONTENT_MARGIN),
        CGSize::new(size.width - 2.0 * CONTENT_MARGIN, size.height - 2.0 * CONTENT_MARGIN),
    ));
    view.ivars().stack.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    view.addSubview(&view.ivars().stack);

    PrefsWindow { window, view }
}
