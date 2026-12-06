//! Identificadores estáveis para nós da árvore, camadas e feições.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! define_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        pub struct $name(pub Uuid);

        impl $name {
            /// Gera um novo identificador aleatório (`UUID v4`).
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// Tenta interpretar um UUID textual.
            #[must_use]
            pub fn parse_str(s: &str) -> Option<Self> {
                Uuid::parse_str(s).ok().map(Self)
            }

            /// Representação hexadecimal compacta sem hífens (segura para nomes de tabela).
            #[must_use]
            pub fn simple_hex(self) -> String {
                self.0.simple().to_string()
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

define_id!(
    NodeId,
    "Identificador de um nó (pasta ou camada) na árvore de Meus Lugares."
);
define_id!(LayerId, "Identificador de uma camada vetorial.");
define_id!(FeatureId, "Identificador de uma feição geográfica.");
