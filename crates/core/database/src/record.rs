use utils::{Uuid, Value};

/// A struct stored in a [`crate::Table`]. Normally implemented with `#[derive(Record)]`.
pub trait Record: Sized + Clone + Send + Sync + 'static {
    /// Collection (table) name inside the scope. Letters, digits, `_` and `-` only.
    const COLLECTION: &'static str;
    fn id(&self) -> Uuid;
    fn to_value(&self) -> Value;
    fn from_value(v: &Value) -> Result<Self, String>;
    /// Fields which generic http crud routes never reveal or accept (`#[record(hidden)]`).
    fn hidden_fields() -> &'static [&'static str] {
        &[]
    }
    /// May the generic http crud routes use `field` for operation `op` (`l`ist, `c`reate, `r`ead,
    /// `u`pdate, `d`elete)? Set per field with `#[tunic_allow(cru)]`; fields without the attribute
    /// are allowed everywhere.
    fn allowed(_field: &str, _op: char) -> bool {
        true
    }
    /// Run the `#[tunic_event(on_c(..), on_u(..), ..)]` hooks of operation `op` on a document that is
    /// about to be stored.
    fn apply_event(_op: char, _doc: &mut Value) {}
    /// Newest version named in `#[tunic_version(vN:..)]` (1 when there is none).
    const VERSION: u32 = 1;
    /// Bring a document written at version `from` up to [`Record::VERSION`] using the
    /// `vN:u(conversion)` functions.
    fn migrate(_doc: &mut Value, _from: u32) -> Result<(), String> {
        Ok(())
    }
    /// [`Record::to_value`] without the hidden fields and the fields that may not be read.
    fn public_value(&self) -> Value {
        self.view('r')
    }
    /// What a listing shows (fields that may not be listed are left out).
    fn list_value(&self) -> Value {
        self.view('l')
    }
    #[doc(hidden)]
    fn view(&self, op: char) -> Value {
        let mut v = self.to_value();
        if let Some(o) = v.as_object_mut() {
            for h in Self::hidden_fields() {
                o.remove(*h);
            }
            o.retain(|k, _| Self::allowed(k, op));
        }
        v
    }
    /// Drop incoming fields that `op` may not set.
    fn filter_input(op: char, doc: &mut Value) {
        if let Some(o) = doc.as_object_mut() {
            for h in Self::hidden_fields() {
                o.remove(*h);
            }
            o.retain(|k, _| Self::allowed(k, op));
        }
    }
}
