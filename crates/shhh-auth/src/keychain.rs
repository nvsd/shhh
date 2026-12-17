//! The system keychain, as generic passwords filed under (service, account).

/// A saved secret, `None` when there is none.
pub fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
    imp::get(service, account)
}

pub fn put(service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
    imp::put(service, account, secret)
}

pub fn delete(service: &str, account: &str) -> Result<(), String> {
    imp::delete(service, account)
}

/// A password found by service alone (browsers file their cookie key this way).
pub fn find_by_service(service: &str) -> Result<Option<Vec<u8>>, String> {
    imp::find_by_service(service)
}

pub fn supported() -> bool {
    cfg!(target_os = "macos")
}

#[cfg(target_os = "macos")]
mod imp {
    use security_framework::base::Error;
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit, SearchResult};
    use security_framework::passwords;

    const NOT_FOUND: i32 = -25300; // errSecItemNotFound

    fn missing(e: &Error) -> bool {
        e.code() == NOT_FOUND
    }

    pub fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        match passwords::get_generic_password(service, account) {
            Ok(v) => Ok(Some(v)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn put(service: &str, account: &str, secret: &[u8]) -> Result<(), String> {
        passwords::set_generic_password(service, account, secret).map_err(|e| e.to_string())
    }

    pub fn delete(service: &str, account: &str) -> Result<(), String> {
        match passwords::delete_generic_password(service, account) {
            Ok(()) => Ok(()),
            Err(e) if missing(&e) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn find_by_service(service: &str) -> Result<Option<Vec<u8>>, String> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .load_data(true)
            .limit(Limit::Max(1))
            .search();
        match found {
            Ok(items) => Ok(items.into_iter().find_map(|r| match r {
                SearchResult::Data(d) => Some(d),
                _ => None,
            })),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    const NO: &str = "this computer's keychain isn't supported by shhh-auth";

    pub fn get(_: &str, _: &str) -> Result<Option<Vec<u8>>, String> {
        Err(NO.into())
    }

    pub fn put(_: &str, _: &str, _: &[u8]) -> Result<(), String> {
        Err(NO.into())
    }

    pub fn delete(_: &str, _: &str) -> Result<(), String> {
        Err(NO.into())
    }

    pub fn find_by_service(_: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}
