# Settings Backup

Settings Backup writes a private TOML copy of the current persisted
`AppConfig` from `config.toml`. It reads the saved file directly, does not use
widget drafts, and never changes the active configuration while exporting.

The backup contains:

- The configuration schema version.
- Startup and tray preferences: close behavior, launch-on-login preference,
  start minimized, and setup or warning acknowledgement flags.
- Dashboard visibility and compact-layout preferences.
- Saved control preferences: preferred charge limit, last manual profile,
  preferred profile ID, and fan-sync preference.
- Automation configuration: enabled state, selected profile IDs, battery
  thresholds, and the saved manual-override flag.
- Named profiles: schema version, ID and name; saved ASUS profile, GPU mode,
  battery limit, fan roles and curve points, and lighting effect/color/options.
- Forward-compatible fields retained by the current config model, including
  unknown fields nested in profiles, curves, and lighting settings.

The config model has no defined fields for credentials, session authorization,
temporary runtime ownership, or privileged recovery markers. However, unknown
future fields are copied exactly as stored and are not inspected or redacted;
they may contain sensitive information. Review the backup before sharing it.
The file may also include private profile names and saved hardware preferences.

Exporting only copies saved settings. It does not apply hardware settings,
change autostart files, resume automation, or enable storage execution. The
backup is not a complete copy of unrelated files. Restore/import is not
supported.

The native Save chooser suggests `rog-helper-settings-backup.toml`. Export
creates a new file with private permissions (0600 on Unix where supported) and
never replaces an existing file or symlink. If a write fails, an incomplete
new file may remain; the UI reports that outcome and does not delete a path
that may have changed since creation.
