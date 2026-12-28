use krate_native_proto::permission::PermissionSet;

use super::{encode, func};
use crate::registry::Registration;

pub fn area(set: PermissionSet) -> Vec<Registration> {
    vec![func("krate/permission.query", move |_, mut args| {
        let set = set.clone();
        async move {
            let name: String = args.required("name")?;
            args.done()?;
            encode(&set.allows(&name))
        }
    })]
}
