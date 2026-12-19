use serde::{Deserialize, Serialize};

use crate::ModelName;
use crate::adapter::AdapterKind;
use derive_more::Display;

#[derive(Clone, Debug, Serialize, Deserialize, Display, Eq, PartialEq, Hash)]
#[display("{model_name} (adapter: {adapter_kind})")]
pub struct ModelIden {
    pub adapter_kind: AdapterKind,
    pub model_name: ModelName,
}

impl ModelIden {
    pub fn new(adapter_kind: impl Into<AdapterKind>, model_name: impl Into<ModelName>) -> Self {
        Self {
            adapter_kind: adapter_kind.into(),
            model_name: model_name.into(),
        }
    }

    pub fn from_static(adapter_kind: impl Into<AdapterKind>, model_name: &'static str) -> Self {
        Self {
            adapter_kind: adapter_kind.into(),
            model_name: ModelName::from_static(model_name),
        }
    }
}

impl ModelIden {
    pub fn from_name<T>(&self, new_name: T) -> ModelIden
    where
        T: AsRef<str> + Into<String>,
    {
        let new_name_ref = new_name.as_ref();

        if &*self.model_name == new_name_ref {
            self.clone()
        } else {
            let model_name = new_name.into();
            ModelIden {
                adapter_kind: self.adapter_kind,
                model_name: model_name.into(),
            }
        }
    }

    pub fn from_optional_name(&self, new_name: Option<String>) -> ModelIden {
        if let Some(new_name) = new_name {
            self.from_name(new_name)
        } else {
            self.clone()
        }
    }

    #[deprecated(note = "use from_optional_name")]
    pub fn with_name_or_clone(&self, new_name: Option<String>) -> ModelIden {
        self.from_optional_name(new_name)
    }
}

impl<T> From<(AdapterKind, T)> for ModelIden
where
    T: Into<ModelName>,
{
    fn from((adapter_kind, model_name): (AdapterKind, T)) -> Self {
        Self {
            adapter_kind,
            model_name: model_name.into(),
        }
    }
}
