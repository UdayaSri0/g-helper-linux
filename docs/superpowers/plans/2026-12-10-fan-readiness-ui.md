# Fan Readiness UI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Explain fan write blockers accurately and make the existing curve editor easier to use without relaxing hardware policy.

**Architecture:** Keep the existing fan policy and D-Bus contract. Derive Setup & Access state from its existing policy fields, and reorganize the existing editor and graph using GTK's wrapping FlowBox.

**Tech Stack:** Rust, GTK4, libadwaita, Cairo, existing unit tests.

**Spec:** User request, sections 5, 10, and 11.

## Global Constraints

- Do not change the production physical-validation allowlist.
- Do not add physical writes or prompt for authorization during diagnostics.
- Keep graph editing local until explicit Apply.
- Keep changes limited to existing Cooling and Setup & Access surfaces.

## Review Focus

- An unverified curve must be reported as awaiting physical validation, even if the helper category is absent; Apply remains disabled.
- Missing helper, incompatible helper, and missing fan category must remain distinct.
- The graph must retain its current point editing behavior and visual-only interpolation disclaimer.
- Narrow layouts must wrap editor and graph into a readable single column.

### Task 1: Fan readiness state

**Files:** `crates/rog-ui/src/main.rs`

- [ ] Add a regression test for an ABI-detected fan with `no_exact_validation_record` and a helper status without the Fans category; expect Physical validation required.
- [ ] Add a test that a compatible helper missing only the Fans category reports backend unavailable, not helper missing.
- [ ] Implement those state distinctions while keeping Apply disabled.
- [ ] Run focused UI tests.

### Task 2: Existing curve preview layout

**Files:** `crates/rog-ui/src/main.rs`, `crates/rog-ui/src/fan_widgets.rs`

- [ ] Group editor and graph in a two-child wrapping FlowBox; retain full-width header, actions, and draft status.
- [ ] Replace duplicate axis titles with readable tick labels and a single title per axis.
- [ ] Run focused UI/widget tests and the requested workspace checks.

### Task 3: Hardware-specific curve envelope

**Files:** `crates/rog-core/src/model.rs`, `crates/rog-core/src/dbus_keys.rs`, `crates/rog-providers/src/fan_write_policy.rs`, `crates/rog-providers/src/hwmon.rs`, `crates/rog-privileged/src/main.rs`, `crates/rog-daemon/src/main.rs`, `crates/rog-ui/src/main.rs`

- [ ] Add validator tests showing no universal high-temperature duty floors are assumed and explicit record floors are enforced.
- [ ] Carry reviewed high-temperature and terminal duty floors through the existing policy decision and optional D-Bus keys.
- [ ] Validate the exact record envelope in both the provider and privileged helper before authorization or writes.
- [ ] Keep the production record table empty and confirm existing test fixtures cannot create production authorization.
- [ ] Run focused policy/provider/helper tests and the locked workspace checks.
