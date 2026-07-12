//! Normalisation de noms et distance de chaîne : le socle du scoring. L'idée
//! vient de Bulk Crap Uninstaller — on ne compare jamais deux noms bruts, on
//! compare des formes normalisées, avec Sift4 pour tolérer les petits écarts.

/// Mots trop répandus pour identifier un programme : un dossier ou une clé qui
/// ne porte que ça ne prouve rien (piège 5). Un nom réduit uniquement à ces
/// mots n'autorise aucune correspondance.
const GENERIC: &[&str] = &[
    "windows", "microsoft", "common", "files", "shared", "data", "cache", "temp",
    "tmp", "update", "updates", "app", "apps", "application", "applications",
    "program", "programs", "software", "tools", "bin", "config", "settings",
    "user", "users", "default", "system", "core", "runtime", "plugins",
    "extensions", "resources", "public", "local", "roaming", "profile",
];

/// Suffixes de plateforme, d'architecture et d'édition : ils varient sans
/// changer l'identité du programme, on les retire avant toute comparaison.
const NOISE: &[&str] = &[
    "x64", "x86", "win64", "win32", "amd64", "arm64", "arm", "64bit", "32bit",
    "bit", "edition", "version", "setup", "installer", "install",
];

/// Un nom prêt à comparer : sa forme aplatie (alphanumériques minuscules,
/// bruit retiré) et ses jetons signifiants.
pub struct Name {
    pub flat: String,
    tokens: Vec<String>,
}

impl Name {
    /// Vrai si au moins un jeton n'est pas un mot générique — sinon comparer ce
    /// nom reviendrait à matcher la moitié du disque.
    pub fn non_generic(&self) -> bool {
        !self.flat.is_empty() && self.tokens.iter().any(|t| !GENERIC.contains(&t.as_str()))
    }

    /// La correspondance floue (sous-chaîne, Sift4) n'est permise qu'au-dessus
    /// du plancher de 5 caractères ; en-dessous, seule l'égalité exacte compte.
    pub fn allows_fuzzy(&self) -> bool {
        self.flat.chars().count() >= 5 && self.non_generic()
    }
}

pub fn normalize(raw: &str) -> Name {
    let lower = raw.to_lowercase();
    let mut tokens: Vec<String> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty() && !NOISE.contains(t))
        .map(str::to_string)
        .collect();
    // Retire les numéros de version en queue (« Python 3 11 », « OBS Studio 30 »)
    // sans toucher aux chiffres d'identité en tête (« 7 Zip », « 3ds Max »).
    while tokens.len() > 1 && tokens.last().is_some_and(|t| t.bytes().all(|b| b.is_ascii_digit())) {
        tokens.pop();
    }
    Name { flat: tokens.concat(), tokens }
}

/// Le type de correspondance entre le nom d'un programme et le nom d'un
/// résidu candidat — l'exact vaut plus que le proche, que le scoring traduit.
pub enum NameMatch {
    Exact,
    Contains,
    Close(f32),
}

/// Compare un nom candidat (dossier, clé, raccourci) à celui du programme.
/// L'égalité exacte de tout le nom est sûre même courte ; la sous-chaîne et le
/// Sift4 exigent le plancher de 5 caractères des deux côtés.
pub fn match_name(app: &Name, candidate: &str) -> Option<NameMatch> {
    let cand = normalize(candidate);
    if !app.non_generic() || cand.flat.is_empty() {
        return None;
    }
    if cand.flat == app.flat {
        return Some(NameMatch::Exact);
    }
    if !app.allows_fuzzy() || !cand.allows_fuzzy() {
        return None;
    }
    if app.flat.contains(&cand.flat) || cand.flat.contains(&app.flat) {
        return Some(NameMatch::Contains);
    }
    let sim = similarity(&app.flat, &cand.flat);
    (sim >= 0.82).then_some(NameMatch::Close(sim))
}

pub fn similarity(a: &str, b: &str) -> f32 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let max = a.len().max(b.len());
    if max == 0 {
        return 1.0;
    }
    1.0 - sift4(&a, &b, 5) as f32 / max as f32
}

/// Sift4 « simplest » (Siderite) : une distance proche de l'édition, linéaire.
/// Toutes les indexations sont gardées — le resync par offset peut pousser un
/// curseur au-delà de sa chaîne, ce qui panique en Rust là où JS renvoyait
/// `undefined`.
fn sift4(s1: &[char], s2: &[char], max_offset: usize) -> usize {
    let (l1, l2) = (s1.len(), s2.len());
    if l1 == 0 {
        return l2;
    }
    if l2 == 0 {
        return l1;
    }
    let (mut c1, mut c2, mut lcss, mut local_cs) = (0usize, 0usize, 0usize, 0usize);
    while c1 < l1 && c2 < l2 {
        if s1[c1] == s2[c2] {
            local_cs += 1;
        } else {
            lcss += local_cs;
            local_cs = 0;
            if c1 != c2 {
                let m = c1.max(c2);
                c1 = m;
                c2 = m;
            }
            let mut i = 0;
            while i < max_offset && (c1 + i < l1 || c2 + i < l2) {
                if c1 + i < l1 && c2 < l2 && s1[c1 + i] == s2[c2] {
                    c1 += i;
                    local_cs += 1;
                    break;
                }
                if c2 + i < l2 && c1 < l1 && s1[c1] == s2[c2 + i] {
                    c2 += i;
                    local_cs += 1;
                    break;
                }
                i += 1;
            }
        }
        c1 += 1;
        c2 += 1;
    }
    lcss += local_cs;
    l1.max(l2) - lcss
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_retire_bruit_et_versions() {
        assert_eq!(normalize("OBS Studio 30.0.2 (64-bit)").flat, "obsstudio");
        assert_eq!(normalize("Python 3.11").flat, "python");
        assert_eq!(normalize("Mozilla Firefox x64").flat, "mozillafirefox");
        // Les chiffres d'identité en tête restent.
        assert_eq!(normalize("7-Zip").flat, "7zip");
        assert_eq!(normalize("3ds Max").flat, "3dsmax");
    }

    #[test]
    fn generique_et_plancher() {
        assert!(!normalize("Common Files").non_generic());
        assert!(!normalize("Update").non_generic());
        assert!(normalize("7-Zip").non_generic());
        // « 7zip » (4 car.) : exact autorisé, flou non.
        assert!(!normalize("7-Zip").allows_fuzzy());
        assert!(normalize("Audacity").allows_fuzzy());
    }

    #[test]
    fn exact_meme_court_flou_seulement_au_dessus_du_plancher() {
        let seven = normalize("7-Zip");
        assert!(matches!(match_name(&seven, "7-Zip"), Some(NameMatch::Exact)));
        // Sous-chaîne courte rejetée (pas de faux positif « 7z »).
        assert!(match_name(&seven, "7z").is_none());

        let audacity = normalize("Audacity");
        assert!(matches!(match_name(&audacity, "audacity"), Some(NameMatch::Exact)));
        assert!(matches!(match_name(&audacity, "Audacty"), Some(NameMatch::Close(_))));
        assert!(match_name(&audacity, "Notepad").is_none());
    }

    #[test]
    fn sous_chaine_exige_cinq_des_deux_cotes() {
        let chrome = normalize("Google Chrome");
        assert!(matches!(match_name(&chrome, "Chrome"), Some(NameMatch::Contains)));
        // « vlc » (3 car.) trop court pour une sous-chaîne.
        let vlc = normalize("VLC media player");
        assert!(match_name(&vlc, "vlc").is_none());
    }

    #[test]
    fn nom_generique_ne_matche_rien() {
        let generic = normalize("Update");
        assert!(match_name(&generic, "Update").is_none());
    }

    #[test]
    fn sift4_longueurs_differentes_ne_panique_pas() {
        // La régression qui compte : chaînes très inégales, curseur qui déborde.
        assert_eq!(sift4(&chars("abcdefghij"), &chars("xyz"), 5), 10);
        assert_eq!(sift4(&chars("kitten"), &chars("sitting"), 5), 3);
        assert_eq!(sift4(&chars(""), &chars("abc"), 5), 3);
        assert!((similarity("audacity", "audacty") - 1.0).abs() < 0.2);
    }

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }
}
