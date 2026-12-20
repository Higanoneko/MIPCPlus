//! 前端只能确认已经展示的计划。取消会丢弃计划，执行会消耗计划。
use mipcplus::{i18n::Lang, ops};

pub enum Confirmation {
    Pairing(ops::PairingReset),
    Uninstall(ops::UninstallPlan),
    Trust(ops::MiDropTrustPlan),
}

impl Confirmation {
    pub fn description(&self, lang: Lang) -> String {
        match self {
            Self::Pairing(plan) => plan.description(lang),
            Self::Uninstall(plan) => plan.description(),
            Self::Trust(plan) => plan.description(lang),
        }
    }

    pub fn execute(self, lang: Lang) -> anyhow::Result<Vec<String>> {
        match self {
            Self::Pairing(plan) => plan.execute(lang),
            Self::Uninstall(plan) => ops::uninstall_product(plan),
            Self::Trust(plan) => ops::trust_midrop_certificate(plan),
        }
    }
}
