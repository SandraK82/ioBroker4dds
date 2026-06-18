//! ACL-Entscheidungslogik — die Kern-Berechtigungsprüfung, 1:1 aus ioBrokers
//! `checkObject` (`db-objects-redis/.../objectsUtils.ts`). Heute läuft sie
//! client-seitig (Ehrensystem, Default-Admin); hier als unabhängig getesteter Kern,
//! der entweder im Bus (Phase-4 Governance) oder konsistent über alle Adapter
//! genutzt werden kann.
//!
//! Permission-Bits (Linux-artig): owner = base<<8, group = base<<4, others = base.
//! base: READ=0x4, WRITE=0x2 (vgl. constants.ts ACCESS_*).

pub const ACCESS_READ: u32 = 0x4;
pub const ACCESS_WRITE: u32 = 0x2;

pub const SYSTEM_ADMIN_USER: &str = "system.user.admin";
pub const SYSTEM_ADMIN_GROUP: &str = "system.group.administrator";

/// Sicherheits-Profil pro Domain (Strategie: Hobby reibungslos, Large-Scale hart).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityProfile {
    /// Single-Host-Hobby: keine Auth/ACL, kein PKI (Default).
    Off,
    /// Heim-LAN: leichte Topic-ACL ohne Zertifikate.
    LanTrust,
    /// Multi-Host: X.509 + signiertes Permissions-XML, AES-GCM, Least-Privilege.
    Governed,
    /// Large-Scale/Compliance: zusätzlich HSM + Audit + per-Topic-Pflicht.
    Regulated,
}

impl SecurityProfile {
    pub fn enforces_acl(self) -> bool {
        matches!(self, SecurityProfile::Governed | SecurityProfile::Regulated)
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "lan-trust" => Some(Self::LanTrust),
            "governed" => Some(Self::Governed),
            "regulated" => Some(Self::Regulated),
            _ => None,
        }
    }
}

/// ACL eines Objekts (Ausschnitt: was die Prüfung braucht).
pub struct ObjectAcl<'a> {
    pub owner: &'a str,
    pub owner_group: &'a str,
    pub object_bits: u32,
}

/// Identität des Anfragers.
pub struct Subject<'a> {
    pub user: &'a str,
    pub groups: &'a [String],
}

impl Subject<'_> {
    fn is_admin(&self) -> bool {
        self.user == SYSTEM_ADMIN_USER || self.groups.iter().any(|g| g == SYSTEM_ADMIN_GROUP)
    }
}

/// Prüft Zugriff auf ein Objekt — exakt wie ioBrokers `checkObject`.
/// `flag` ist die Basis-Permission (`ACCESS_READ`/`ACCESS_WRITE`).
pub fn check_object_access(acl: &ObjectAcl, subject: &Subject, flag: u32) -> bool {
    if subject.is_admin() {
        return true;
    }
    if acl.owner == subject.user {
        acl.object_bits & (flag << 8) != 0 // owner-Bits
    } else if subject.groups.iter().any(|g| g == acl.owner_group) {
        acl.object_bits & (flag << 4) != 0 // group-Bits
    } else {
        acl.object_bits & flag != 0 // others-Bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(g: &[&str]) -> Vec<String> {
        g.iter().map(|s| s.to_string()).collect()
    }

    // 0x644: owner rw, group r, others r.
    const DEFAULT: u32 = 0x644;

    #[test]
    fn admin_user_and_group_always_allowed() {
        let acl = ObjectAcl {
            owner: "system.user.x",
            owner_group: "system.group.x",
            object_bits: 0,
        };
        let g = groups(&[]);
        assert!(check_object_access(
            &acl,
            &Subject {
                user: SYSTEM_ADMIN_USER,
                groups: &g
            },
            ACCESS_WRITE
        ));
        let ga = groups(&[SYSTEM_ADMIN_GROUP]);
        assert!(check_object_access(
            &acl,
            &Subject {
                user: "system.user.x",
                groups: &ga
            },
            ACCESS_WRITE
        ));
    }

    #[test]
    fn owner_rights() {
        let acl = ObjectAcl {
            owner: "system.user.alice",
            owner_group: "system.group.users",
            object_bits: DEFAULT,
        };
        let g = groups(&[]);
        let alice = Subject {
            user: "system.user.alice",
            groups: &g,
        };
        assert!(check_object_access(&acl, &alice, ACCESS_READ)); // owner read
        assert!(check_object_access(&acl, &alice, ACCESS_WRITE)); // owner write (0x200 set)
    }

    #[test]
    fn group_member_read_only_under_default() {
        let acl = ObjectAcl {
            owner: "system.user.alice",
            owner_group: "system.group.users",
            object_bits: DEFAULT,
        };
        let g = groups(&["system.group.users"]);
        let bob = Subject {
            user: "system.user.bob",
            groups: &g,
        };
        assert!(check_object_access(&acl, &bob, ACCESS_READ)); // group read (0x40)
        assert!(!check_object_access(&acl, &bob, ACCESS_WRITE)); // group write (0x20) NICHT gesetzt
    }

    #[test]
    fn others_read_only_under_default() {
        let acl = ObjectAcl {
            owner: "system.user.alice",
            owner_group: "system.group.users",
            object_bits: DEFAULT,
        };
        let g = groups(&["system.group.other"]);
        let stranger = Subject {
            user: "system.user.eve",
            groups: &g,
        };
        assert!(check_object_access(&acl, &stranger, ACCESS_READ)); // others read (0x4)
        assert!(!check_object_access(&acl, &stranger, ACCESS_WRITE)); // others write (0x2) nicht gesetzt
    }

    #[test]
    fn no_rights_when_bits_clear() {
        let acl = ObjectAcl {
            owner: "system.user.alice",
            owner_group: "system.group.users",
            object_bits: 0x600,
        };
        let g = groups(&["system.group.users"]);
        let bob = Subject {
            user: "system.user.bob",
            groups: &g,
        };
        assert!(!check_object_access(&acl, &bob, ACCESS_READ)); // group read-Bit 0x40 nicht gesetzt
    }

    #[test]
    fn security_profile_parse_and_enforce() {
        assert_eq!(SecurityProfile::parse("off"), Some(SecurityProfile::Off));
        assert_eq!(
            SecurityProfile::parse("governed"),
            Some(SecurityProfile::Governed)
        );
        assert_eq!(SecurityProfile::parse("nonsense"), None);
        assert!(!SecurityProfile::Off.enforces_acl());
        assert!(SecurityProfile::Governed.enforces_acl());
    }
}
