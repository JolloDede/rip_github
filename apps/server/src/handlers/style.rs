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

/// A quiet button, such as "Sign out".
pub const BUTTON_SECONDARY: &str = "inline-flex items-center justify-center rounded-control \
    border border-line bg-surface px-4 py-2 font-medium text-ink shadow-card \
    hover:border-accent hover:text-accent \
    focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/40";

pub const LINK: &str = "font-medium text-accent underline-offset-4 hover:text-accent-hover hover:underline";

/// Body text next to a form ("New here? ...").
pub const MUTED: &str = "text-sm text-ink-muted";

/// A form-level or field-level error message.
pub const ERROR: &str = "form-error rounded-control border border-danger/40 bg-danger/10 \
    px-3 py-2 text-sm text-danger";
