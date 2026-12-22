//! Tailwind class lists shared by the page templates.
//!
//! The colors (`accent`, `ink`, `line`, ...) are the theme tokens defined in
//! `assets/index.css`. Tailwind finds these strings by scanning `src/`, so a
//! class has to appear here (or in a template) as a whole literal, never
//! assembled with `format!`.

/// `<body>`: page background and default text.
pub const BODY: &str = "min-h-screen bg-canvas font-sans text-ink antialiased";

/// `<main>`: centered content column.
pub const MAIN: &str = "mx-auto flex max-w-lg flex-col gap-6 px-4 py-12";

pub const H1: &str = "font-sans text-3xl font-bold tracking-tight text-ink";

/// A card around a form.
pub const FORM: &str =
    "flex flex-col gap-1.5 rounded-card [&>button]:mt-4 border border-line bg-surface p-6 shadow-card";

pub const LABEL: &str = "mt-3 text-sm font-medium text-ink first-of-type:mt-0";

/// Text inputs. A field with `aria-invalid="true"` gets the danger colors.
pub const INPUT: &str = "w-full rounded-control border border-line bg-surface px-3 py-2 text-ink \
    placeholder:text-ink-muted shadow-card \
    focus:outline-none focus:border-accent focus:ring-2 focus:ring-accent/30 \
    disabled:bg-surface-muted disabled:opacity-60 \
    aria-[invalid=true]:border-danger aria-[invalid=true]:focus:ring-danger/30";

pub const RADIO: &str = "size-4 accent-accent";

pub const FIELDSET: &str = "mt-3 flex flex-col gap-2";

pub const LEGEND: &str = "mb-1 text-sm font-medium text-ink";

pub const RADIO_LABEL: &str = "flex items-center gap-2 text-sm text-ink";

/// Hint text under a field.
pub const HELP: &str = "text-xs text-ink-muted";

/// The primary (fuchsia) button; also fits an `<a>` that acts as one.
pub const BUTTON: &str = "inline-flex items-center justify-center rounded-control \
    bg-accent px-4 py-2 font-medium text-accent-ink shadow-card \
    hover:bg-accent-hover \
    focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/40 focus-visible:ring-offset-2 \
    focus-visible:ring-offset-canvas \
    disabled:opacity-60";


pub const LINK: &str = "font-medium text-accent underline-offset-4 hover:text-accent-hover hover:underline";

/// Body text next to a form ("New here? ...").
pub const MUTED: &str = "text-sm text-ink-muted";

/// A form-level or field-level error message.
pub const ERROR: &str = "form-error rounded-control border border-danger/40 bg-danger/10 \
    px-3 py-2 text-sm text-danger";

/// The top navigation bar (`layout::navbar`).
pub const NAV: &str = "sticky top-0 z-20 border-b border-line bg-surface/90 backdrop-blur";

pub const NAV_INNER: &str = "mx-auto flex h-14 max-w-5xl items-center justify-between gap-4 px-4";

/// The site name on the left of the bar.
pub const NAV_BRAND: &str = "text-lg font-bold tracking-tight text-accent hover:text-accent-hover";

/// A plain text link in the bar ("Sign in").
pub const NAV_LINK: &str = "rounded-control px-3 py-2 text-sm font-medium text-ink hover:text-accent";

/// The `<summary>` that opens a nav dropdown ("+", the user's name).
pub const NAV_BUTTON: &str = "flex cursor-pointer list-none items-center gap-1 rounded-control \
    border border-line bg-surface px-3 py-1.5 text-sm font-medium text-ink shadow-card select-none \
    [&::-webkit-details-marker]:hidden \
    hover:border-accent hover:text-accent group-open:border-accent group-open:text-accent \
    focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/40";

/// The small "▾" next to a dropdown's label; flips while it is open.
pub const CARET: &str = "text-xs text-ink-muted transition-transform group-open:rotate-180";

/// A `<details>` dropdown in the nav bar.
pub const DROPDOWN: &str = "group relative";

/// The panel a dropdown opens, aligned to its right edge.
pub const DROPDOWN_MENU: &str = "absolute right-0 mt-2 w-56 overflow-hidden rounded-card \
    border border-line bg-surface py-1 shadow-card";

/// A line of muted text at the top of a dropdown ("Signed in as ...").
pub const DROPDOWN_HEADER: &str = "border-b border-line px-4 py-2 text-sm text-ink-muted";

/// A link or button inside a dropdown.
pub const DROPDOWN_ITEM: &str = "block w-full px-4 py-2 text-left text-sm text-ink \
    hover:bg-brand-50 hover:text-accent dark:hover:bg-surface-muted \
    focus:outline-none focus-visible:bg-brand-50 dark:focus-visible:bg-surface-muted";

// ---------------------------------------------------------------------------
// Code browser (`browse.rs`)
// ---------------------------------------------------------------------------

/// `<main>` for pages that show code: as wide as the navigation bar.
pub const MAIN_WIDE: &str = "mx-auto flex max-w-5xl flex-col gap-5 px-4 py-8";

/// "owner / name" at the top of every repository page.
pub const REPO_TITLE: &str = "flex flex-wrap items-center gap-2 text-xl text-ink";

/// The "Code" / "Commits" tabs under the repository title.
pub const TABS: &str = "-mb-px flex gap-1 border-b border-line text-sm";

pub const TAB: &str = "border-b-2 border-transparent px-3 py-2 font-medium text-ink-muted \
    hover:border-line hover:text-ink";

pub const TAB_ACTIVE: &str = "border-b-2 border-accent px-3 py-2 font-medium text-ink";

/// The row above a file list or file: branch picker, breadcrumbs, buttons.
pub const TOOLBAR: &str = "flex flex-wrap items-center gap-3";

/// A secondary, outlined button; also fits an `<a>`.
pub const BUTTON_SECONDARY: &str = "inline-flex items-center gap-1 rounded-control border border-line \
    bg-surface px-3 py-1.5 text-sm font-medium text-ink shadow-card \
    hover:border-accent hover:text-accent \
    focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/40";

/// The branch and tag picker's panel, aligned to its left edge.
pub const REF_MENU: &str = "absolute left-0 z-10 mt-2 max-h-80 w-72 overflow-y-auto rounded-card \
    border border-line bg-surface py-1 shadow-card";

/// The current branch or tag in the picker.
pub const DROPDOWN_ITEM_ACTIVE: &str = "block w-full truncate bg-brand-50 px-4 py-2 text-left text-sm \
    font-medium text-accent dark:bg-surface-muted";

/// `a / b / c.rs` above a file list or file.
pub const BREADCRUMBS: &str = "flex min-w-0 flex-wrap items-center gap-1 font-mono text-sm";

/// A bordered card around a file list, a file or a README.
pub const PANEL: &str = "overflow-hidden rounded-card border border-line bg-surface shadow-card";

/// The header strip of a [`PANEL`] (latest commit, file name and size).
pub const PANEL_HEADER: &str = "flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-line \
    bg-surface-muted px-4 py-2.5 text-sm text-ink-muted";

/// One row of a file list or commit list.
pub const LIST_ROW: &str = "flex items-center gap-3 border-b border-line px-4 py-2 text-sm \
    last:border-b-0 hover:bg-surface-muted";

/// The file or directory icon at the start of a [`LIST_ROW`].
pub const ENTRY_ICON: &str = "w-4 shrink-0 text-center text-ink-muted";

/// A file or directory name in a [`LIST_ROW`].
pub const ENTRY_LINK: &str = "min-w-0 flex-1 truncate text-ink hover:text-accent hover:underline";

/// Size or date at the end of a [`LIST_ROW`].
pub const ENTRY_META: &str = "shrink-0 text-xs text-ink-muted tabular-nums";

/// An abbreviated commit hash.
pub const HASH: &str = "font-mono text-xs text-ink-muted hover:text-accent";

/// A muted paragraph inside a [`PANEL`] (empty repository, binary file).
pub const PANEL_NOTE: &str = "px-4 py-8 text-center text-sm text-ink-muted";

/// "Commits on Dec 21, 2026" above a group of commits.
pub const LOG_DAY: &str = "text-sm font-medium text-ink-muted";

/// Previous / next page links under the commit log.
pub const PAGER: &str = "flex justify-center gap-3";

/// The message body on a commit page.
pub const COMMIT_BODY: &str = "whitespace-pre-wrap break-words px-4 py-4 font-mono text-sm text-ink";

/// Label / value rows on a commit page.
pub const META_GRID: &str = "grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1.5 px-4 py-4 text-sm";

pub const META_LABEL: &str = "text-ink-muted";

/// A section heading under the page title ("Your repositories").
pub const H2: &str = "text-lg font-semibold tracking-tight text-ink";

/// The stack of repository cards on the home page.
pub const REPO_LIST: &str = "flex flex-col gap-3";

/// One repository in a list: the whole card links to its page.
pub const REPO_CARD: &str = "group flex flex-col gap-2 rounded-card border border-line bg-surface p-4 \
    shadow-card transition-colors hover:border-accent \
    focus:outline-none focus-visible:border-accent focus-visible:ring-2 focus-visible:ring-accent/40";

/// The repository's name on a card.
pub const REPO_CARD_TITLE: &str =
    "min-w-0 truncate font-semibold text-accent group-hover:text-accent-hover";

/// The repository's description on a card.
pub const REPO_CARD_DESCRIPTION: &str = "line-clamp-2 text-sm text-ink-muted";

/// The "Public" pill on a card.
pub const BADGE: &str = "shrink-0 rounded-full border border-line px-2 py-0.5 text-xs font-medium \
    text-ink-muted";

/// The "Private" pill on a card, in the accent color.
pub const BADGE_ACCENT: &str = "shrink-0 rounded-full border border-accent/40 bg-brand-50 px-2 \
    py-0.5 text-xs font-medium text-accent dark:bg-accent/10";

/// The card shown in place of the list when there are no repositories.
pub const EMPTY_CARD: &str = "flex flex-col items-start gap-3 rounded-card border border-dashed \
    border-line bg-surface p-6 text-sm text-ink-muted";

/// A smaller primary button, for next to a section heading.
pub const BUTTON_SMALL: &str = "inline-flex items-center justify-center rounded-control \
    bg-accent px-3 py-1.5 text-sm font-medium text-accent-ink shadow-card \
    hover:bg-accent-hover \
    focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/40 focus-visible:ring-offset-2 \
    focus-visible:ring-offset-canvas";

/// The grey count pill after a heading ("Repositories 3").
pub const COUNT: &str = "ml-1 rounded-full bg-surface-muted px-2 py-0.5 align-middle text-xs \
    font-medium text-ink-muted";

/// The avatar and name at the top of a profile page.
pub const PROFILE_HEADER: &str = "flex items-center gap-4";

/// The round initial standing in for a profile picture.
pub const AVATAR: &str = "flex size-16 shrink-0 items-center justify-center rounded-full \
    bg-brand-100 text-2xl font-bold text-accent ring-2 ring-accent/30 dark:bg-accent/15";

/// The username on a profile page.
pub const PROFILE_NAME: &str = "truncate text-2xl font-bold tracking-tight text-ink";

/// One SSH key on `/settings/keys`: name, fingerprint and dates, with its
/// delete button on the right.
pub const KEY_CARD: &str = "flex items-center justify-between gap-4 rounded-card border border-line \
    bg-surface p-4";
