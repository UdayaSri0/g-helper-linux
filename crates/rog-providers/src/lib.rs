//! Provider layer: DBus clients + sysfs readers.

pub mod asusd;
pub mod aura;
pub mod aura_hid;
pub mod cpu;
pub mod dbus;
pub mod display;
pub mod fan_write_policy;
pub mod hwmon;
pub mod kbd_backlight;
pub mod lighting;
pub mod memory;
pub mod nvidia_smi;
pub mod power_supply;
pub mod setup;
pub mod setup_assistant;
pub mod storage;
pub mod storage_health;
pub mod supergfx;
pub mod thermal_sensors;
pub mod upower;

pub mod traits;
