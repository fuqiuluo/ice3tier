//! 谁可以往哪个网络添加设备：配置文件里的 `[[allow]]`。没有一条规则说可以的账号一律不行。
//!
//! 一条规则说一个网络、加进哪些分组，和哪些人可以：身份源给的编号（`sub`）、核实过的邮箱、邮箱的域名、ID Token 里
//! `groups` 声明的组，满足任意一样就算。几条规则说同一个网络时，分组合起来。批准、领取、注册时分别复核。
//! 在设备加入之前，网络和分组必须始终与确认页一致。

use std::collections::{BTreeMap, BTreeSet};

use crate::store::LoginIdentity;

/// 一条规则。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rule {
    /// 网络的名字。
    pub network: String,
    /// 设备加入时进的分组（名字）。不写是只在 `All` 里。
    pub groups: Vec<String>,
    /// 身份源给的编号（`sub`），原样比较。
    pub subjects: BTreeSet<String>,
    /// 邮箱，不分大小写。身份源要说它核实过（`email_verified`）。
    pub emails: BTreeSet<String>,
    /// 邮箱 `@` 后面的域名，不分大小写；不含子域名。同样要核实过。
    pub email_domains: BTreeSet<String>,
    /// ID Token 里 `groups` 声明的组，原样比较。
    pub claim_groups: BTreeSet<String>,
}

impl Rule {
    /// 这条规则至少说了一种人。什么人都没说的规则在读配置时就拒绝：免得写漏了变成谁都可以。
    #[must_use]
    pub fn names_someone(&self) -> bool {
        !(self.subjects.is_empty() && self.emails.is_empty() && self.email_domains.is_empty() && self.claim_groups.is_empty())
    }

    fn matches(&self, identity: &LoginIdentity) -> bool {
        if self.subjects.contains(&identity.subject) {
            return true;
        }
        if identity.groups.iter().any(|group| self.claim_groups.contains(group)) {
            return true;
        }
        let Some(email) = identity.email.as_deref().filter(|_| identity.email_verified).map(str::to_ascii_lowercase) else {
            return false;
        };
        if self.emails.contains(&email) {
            return true;
        }
        email.rsplit_once('@').is_some_and(|(local, domain)| !local.is_empty() && self.email_domains.contains(domain))
    }
}

/// 一个人能往一个网络加设备：网络和分组的名字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub network: String,
    /// 按名字排，不重复。
    pub groups: Vec<String>,
}

/// 全部规则。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    /// 只认这个身份源说的人：存着的身份是别的身份源的（配置换了身份源）时什么都不能做。
    pub issuer: String,
    pub rules: Vec<Rule>,
}

impl Policy {
    /// 这个人能往哪些网络加设备，按网络的名字排。
    #[must_use]
    pub fn grants(&self, identity: &LoginIdentity) -> Vec<Grant> {
        if identity.issuer != self.issuer {
            return Vec::new();
        }
        let mut networks: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for rule in self.rules.iter().filter(|rule| rule.matches(identity)) {
            networks.entry(&rule.network).or_default().extend(rule.groups.iter().map(String::as_str));
        }
        networks
            .into_iter()
            .map(|(network, groups)| Grant { network: network.to_owned(), groups: groups.into_iter().map(str::to_owned).collect() })
            .collect()
    }

    /// 这个人能不能往叫 `network` 的网络加设备，能的话进哪些分组。
    #[must_use]
    pub fn grant(&self, identity: &LoginIdentity, network: &str) -> Option<Grant> {
        self.grants(identity).into_iter().find(|grant| grant.network == network)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "https://idp.example.com";

    fn identity(subject: &str, email: Option<&str>, verified: bool, groups: &[&str]) -> LoginIdentity {
        LoginIdentity {
            issuer: ISSUER.to_owned(),
            subject: subject.to_owned(),
            expires_at: u64::MAX,
            email: email.map(str::to_owned),
            email_verified: verified,
            name: None,
            groups: groups.iter().map(|group| (*group).to_owned()).collect(),
        }
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn policy() -> Policy {
        Policy {
            issuer: ISSUER.to_owned(),
            rules: vec![
                Rule { network: "office".into(), groups: vec!["laptops".into()], email_domains: set(&["example.com"]), ..Rule::default() },
                Rule { network: "office".into(), groups: vec!["admins".into()], claim_groups: set(&["ops"]), ..Rule::default() },
                Rule { network: "lab".into(), emails: set(&["alice@example.com"]), subjects: set(&["robot-7"]), ..Rule::default() },
            ],
        }
    }

    #[test]
    fn a_verified_email_or_domain_a_subject_or_a_group_lets_someone_in() {
        let policy = policy();
        let alice = identity("a-1", Some("Alice@Example.com"), true, &[]);
        let grants = policy.grants(&alice);
        assert_eq!(grants.iter().map(|grant| grant.network.as_str()).collect::<Vec<_>>(), ["lab", "office"]);
        assert_eq!(policy.grant(&alice, "office").unwrap().groups, ["laptops"]);

        let operator = identity("o-1", Some("bob@example.com"), true, &["ops"]);
        assert_eq!(policy.grant(&operator, "office").unwrap().groups, ["admins", "laptops"], "两条规则说同一个网络时分组合起来");
        assert_eq!(policy.grant(&operator, "lab"), None);

        let robot = identity("robot-7", None, false, &[]);
        assert_eq!(policy.grants(&robot).len(), 1);
    }

    #[test]
    fn nobody_else_gets_anything() {
        let policy = policy();
        for stranger in [
            identity("x", Some("alice@example.com"), false, &[]),
            identity("x", Some("mallory@example.com.evil.net"), true, &[]),
            identity("x", Some("mallory@sub.example.com"), true, &[]),
            identity("x", Some("@example.com"), true, &[]),
            identity("x", None, false, &["OPS"]),
            identity("ROBOT-7", None, false, &[]),
        ] {
            assert_eq!(policy.grants(&stranger), Vec::new(), "{stranger:?}");
        }
        let elsewhere = LoginIdentity { issuer: "https://other.example.com".into(), ..identity("robot-7", None, false, &[]) };
        assert_eq!(policy.grants(&elsewhere), Vec::new(), "别的身份源说的人不认");
    }

    #[test]
    fn a_rule_must_name_someone() {
        assert!(!Rule { network: "office".into(), ..Rule::default() }.names_someone());
        assert!(Rule { network: "office".into(), subjects: set(&["x"]), ..Rule::default() }.names_someone());
    }
}
