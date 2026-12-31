#[path = r"..\..\..\src\battery.rs"]
pub mod battery;
#[path = r"..\..\..\src\connections.rs"]
pub mod connections;
#[path = r"..\..\..\src\devices.rs"]
pub mod devices;
#[path = r"..\..\..\src\inventory.rs"]
pub mod inventory;
pub mod store;
#[path = r"..\..\..\src\winrt.rs"]
pub mod winrt;

pub mod profiles {
    // The classic model only needs save() from its UI. Use the host's atomic writer.
    use crate::store as pulse_ui;
    include!(r"..\..\..\src\profiles.rs");
}
