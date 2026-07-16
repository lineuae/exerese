//! Objets système : services (SCM) et tâches planifiées (planificateur) dont
//! l'exécutable vit DANS le dossier d'installation. Ce lien est le seul retenu —
//! jamais un match de nom : retirer un service parce qu'il ressemble au nom de
//! l'app casserait la machine. Sans dossier d'installation résolu, on ne cherche
//! pas (rien de sûr où rattacher).
//!
//! Le finder est pur : il lit les objets à travers `super::env::SystemObjects`.
//! L'énumération réelle (Win32 pour le SCM, COM pour le planificateur — lecture
//! seule, jamais le registre brut) vit dans `LiveSystemObjects`, ici même car
//! trop lourde pour le joint générique. Un `SystemFixture` la rejoue en test.
//!
//! Les règles de pare-feu (INetFwPolicy2) sont la troisième famille prévue : leur
//! énumération passe par IEnumVARIANT, que `windows` 0.61 n'expose pas sous nos
//! features — reporté (voir TODO.md) plutôt qu'attaqué par un vtable brut.

use windows::core::{Interface, BSTR, PCWSTR, PWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QueryServiceConfigW,
    ENUM_SERVICE_STATUS_PROCESSW, QUERY_SERVICE_CONFIGW, SC_ENUM_PROCESS_INFO, SC_HANDLE,
    SC_MANAGER_ENUMERATE_SERVICE, SERVICE_QUERY_CONFIG, SERVICE_STATE_ALL, SERVICE_WIN32,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskFolder, ITaskService, TaskScheduler, TASK_ENUM_HIDDEN,
};
use windows::Win32::System::Variant::{VARIANT, VT_I4};

use super::env::{ServiceInfo, SystemObjects, TaskInfo};
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind};
use crate::inventory::parse_command_exe;

/// Le finder pur : un objet n'est retenu que si son exécutable tombe dans le
/// dossier d'installation. Aucun accès machine ici — tout vient du provider.
pub fn find(sys: &dyn SystemObjects, ctx: &Context, out: &mut Vec<Candidate>) {
    if ctx.install_dir.is_none() {
        return;
    }
    for svc in sys.services() {
        if let Some(exe) = binary_inside(ctx, &svc.binary) {
            let label = if svc.display.is_empty() { svc.name.clone() } else { svc.display };
            add(
                out,
                ResidueKind::Service,
                svc.name,
                label,
                format!("Service Windows dont l'exécutable est dans le dossier d'installation : {exe}."),
            );
        }
    }
    for task in sys.tasks() {
        if let Some(exe) = task.actions.iter().find_map(|a| binary_inside(ctx, a)) {
            let name = if task.name.is_empty() { task.path.clone() } else { task.name };
            add(
                out,
                ResidueKind::ScheduledTask,
                task.path,
                name,
                format!("Tâche planifiée dont l'action exécute un fichier du dossier d'installation : {exe}."),
            );
        }
    }
}

fn add(out: &mut Vec<Candidate>, kind: ResidueKind, id: String, label: String, evidence: String) {
    out.push(Candidate::new(kind, Category::System, id, label).signal(Signal::SystemObject(evidence)));
}

/// L'exécutable revendiqué par l'objet, s'il tombe dans le dossier
/// d'installation — le seul lien qui autorise sa proposition.
fn binary_inside(ctx: &Context, raw_path: &str) -> Option<String> {
    let exe = parse_command_exe(raw_path)?;
    ctx.inside_install_dir(&canon(&exe)).then_some(exe)
}

// --- Le provider réel : SCM + planificateur ---------------------------------

pub struct LiveSystemObjects;

impl SystemObjects for LiveSystemObjects {
    fn services(&self) -> Vec<ServiceInfo> {
        unsafe { live_services() }
    }
    fn tasks(&self) -> Vec<TaskInfo> {
        // L'énumération COM du planificateur initialise COM le temps du scan.
        let _com = Com::init();
        unsafe { live_tasks() }
    }
}

// --- Services (SCM) ---------------------------------------------------------

unsafe fn live_services() -> Vec<ServiceInfo> {
    let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ENUMERATE_SERVICE) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for svc in enumerate_services(scm) {
        if let Some(binary) = service_binary(scm, &svc.name) {
            out.push(ServiceInfo { name: svc.name, display: svc.display, binary });
        }
    }
    let _ = CloseServiceHandle(scm);
    out
}

struct ServiceEntry {
    name: String,
    display: String,
}

/// Énumère les services Win32 (jamais les pilotes) par le double appel classique
/// d'`EnumServicesStatusExW` : un premier pour la taille, un second pour lire.
/// Le tampon est aligné (Vec<u64>) car il porte des pointeurs.
unsafe fn enumerate_services(scm: SC_HANDLE) -> Vec<ServiceEntry> {
    let mut needed = 0u32;
    let mut returned = 0u32;
    let mut resume = 0u32;
    let _ = EnumServicesStatusExW(
        scm,
        SC_ENUM_PROCESS_INFO,
        SERVICE_WIN32,
        SERVICE_STATE_ALL,
        None,
        &mut needed,
        &mut returned,
        Some(&mut resume),
        PCWSTR::null(),
    );
    if needed == 0 {
        return Vec::new();
    }
    let mut store = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let buf = std::slice::from_raw_parts_mut(store.as_mut_ptr() as *mut u8, needed as usize);
    resume = 0;
    if EnumServicesStatusExW(
        scm,
        SC_ENUM_PROCESS_INFO,
        SERVICE_WIN32,
        SERVICE_STATE_ALL,
        Some(buf),
        &mut needed,
        &mut returned,
        Some(&mut resume),
        PCWSTR::null(),
    )
    .is_err()
    {
        return Vec::new();
    }
    let services =
        std::slice::from_raw_parts(store.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, returned as usize);
    services
        .iter()
        .map(|s| ServiceEntry { name: pwstr(s.lpServiceName), display: pwstr(s.lpDisplayName) })
        .collect()
}

unsafe fn service_binary(scm: SC_HANDLE, name: &str) -> Option<String> {
    let wname = wide(name);
    let svc = OpenServiceW(scm, PCWSTR(wname.as_ptr()), SERVICE_QUERY_CONFIG).ok()?;
    let mut needed = 0u32;
    let _ = QueryServiceConfigW(svc, None, 0, &mut needed);
    if needed == 0 {
        let _ = CloseServiceHandle(svc);
        return None;
    }
    let mut store = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let cfg = store.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    let ok = QueryServiceConfigW(svc, Some(cfg), needed, &mut needed).is_ok();
    let _ = CloseServiceHandle(svc);
    ok.then(|| pwstr((*cfg).lpBinaryPathName)).filter(|s| !s.is_empty())
}

// --- Tâches planifiées (ITaskService) ---------------------------------------

unsafe fn live_tasks() -> Vec<TaskInfo> {
    let Ok(service) = CoCreateInstance::<_, ITaskService>(&TaskScheduler, None, CLSCTX_ALL) else {
        return Vec::new();
    };
    let empty = VARIANT::default();
    if service.Connect(&empty, &empty, &empty, &empty).is_err() {
        return Vec::new();
    }
    let Ok(root) = service.GetFolder(&BSTR::from("\\")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk_folder(&root, &mut out);
    out
}

unsafe fn walk_folder(folder: &ITaskFolder, out: &mut Vec<TaskInfo>) {
    // \Microsoft est le dossier de tâches de Windows : jamais parcouru.
    if let Ok(path) = folder.Path() {
        if path.to_string().to_lowercase().starts_with(r"\microsoft") {
            return;
        }
    }
    if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
        if let Ok(count) = tasks.Count() {
            for i in 1..=count {
                if let Ok(task) = tasks.get_Item(&variant_index(i)) {
                    if let Some(info) = task_info(&task) {
                        out.push(info);
                    }
                }
            }
        }
    }
    if let Ok(subs) = folder.GetFolders(0) {
        if let Ok(count) = subs.Count() {
            for i in 1..=count {
                if let Ok(sub) = subs.get_Item(&variant_index(i)) {
                    walk_folder(&sub, out);
                }
            }
        }
    }
}

/// Les chemins d'exécutable des actions d'une tâche — vide si elle n'en a aucune
/// (le finder l'écartera de lui-même). Le provider ne décide pas ; il rapporte.
unsafe fn task_info(task: &IRegisteredTask) -> Option<TaskInfo> {
    let def = task.Definition().ok()?;
    let actions = def.Actions().ok()?;
    let mut count = 0i32;
    actions.Count(&mut count).ok()?;
    let mut exes = Vec::new();
    for i in 1..=count {
        let Ok(action) = actions.get_Item(i) else {
            continue;
        };
        let Ok(exec) = action.cast::<IExecAction>() else {
            continue;
        };
        let mut path = BSTR::default();
        if exec.Path(&mut path).is_err() {
            continue;
        }
        let exe = path.to_string();
        if !exe.is_empty() {
            exes.push(exe);
        }
    }
    if exes.is_empty() {
        return None;
    }
    let full = task.Path().map(|b| b.to_string()).unwrap_or_default();
    let name = task.Name().map(|b| b.to_string()).unwrap_or_else(|_| full.clone());
    Some(TaskInfo { path: full, name, actions: exes })
}

/// Un VARIANT VT_I4 : l'index 1-based qu'attendent les collections COM du
/// planificateur (elles n'offrent que `get_Item(&VARIANT)`).
fn variant_index(n: i32) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = n;
    }
    v
}

// --- COM + petits utilitaires -----------------------------------------------

struct Com {
    owned: bool,
}

impl Com {
    fn init() -> Com {
        // S_FALSE (déjà initialisé, même mode) réussit et doit être équilibré ;
        // RPC_E_CHANGED_MODE échoue → COM tourne déjà en MTA, on n'y touche pas.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Com { owned: hr.is_ok() }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}

unsafe fn pwstr(p: PWSTR) -> String {
    if p.is_null() {
        String::new()
    } else {
        p.to_string().unwrap_or_default()
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::env::SystemFixture;
    use crate::scan::score::finalize;
    use crate::scan::{Confidence, Guard, Residue, ScanSeed};

    fn residues(seed: &ScanSeed, sys: &dyn SystemObjects) -> Vec<Residue> {
        let ctx = Context::new(seed);
        let inventory = crate::inventory::Inventory { programs: Vec::new(), warnings: Vec::new() };
        let guard = Guard::new(seed, &inventory);
        let mut candidates = Vec::new();
        find(sys, &ctx, &mut candidates);
        candidates.into_iter().filter_map(|c| finalize(c, &ctx, &guard)).collect()
    }

    fn seed() -> ScanSeed {
        ScanSeed {
            name: "ExereseSys".into(),
            publisher: None,
            // Dossier sans espace : les chemins d'action de tâche du fixture, non
            // cités et inexistants, se parsent alors sans dépendre du disque.
            install_dir: Some(r"C:\ExereseSys".into()),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        }
    }

    /// Un service et une tâche dont l'exécutable tombe dans le dossier
    /// d'installation sortent (Très sûr, catégorie Système) ; ceux qui pointent
    /// ailleurs — un service Windows, une tâche système — ne sont jamais proposés.
    /// Le lien est l'exécutable, jamais la ressemblance de nom.
    #[test]
    fn seuls_les_objets_dont_l_exe_est_dans_le_dossier_sortent() {
        let sys = SystemFixture::new()
            .service("ExSvc", "Service Exerese", r#""C:\ExereseSys\daemon.exe" -run"#)
            .service("Dhcp", "Client DHCP", r"C:\Ailleurs\svc.exe -k netsvcs")
            .task(r"\ExereseSys\Updater", "Updater", &[r"C:\ExereseSys\update.exe"])
            .task(r"\Microsoft\Windows\Defrag", "Defrag", &[r"C:\Windows\System32\defrag.exe"]);

        let r = residues(&seed(), &sys);

        let service = r.iter().find(|r| r.kind == ResidueKind::Service).expect("le service du dossier");
        assert_eq!(service.path, "ExSvc");
        assert_eq!(service.category, Category::System);
        assert_eq!(service.confidence, Confidence::TresSur);

        let task = r.iter().find(|r| r.kind == ResidueKind::ScheduledTask).expect("la tâche du dossier");
        assert_eq!(task.path, r"\ExereseSys\Updater");

        assert_eq!(r.len(), 2, "ni le service Windows ni la tâche système ne doivent sortir");
    }

    /// Sans dossier d'installation résolu, le finder ne cherche aucun objet
    /// système : il n'y a pas de point d'ancrage sûr.
    #[test]
    fn sans_dossier_aucun_objet_systeme() {
        let mut seed = seed();
        seed.install_dir = None;
        let sys = SystemFixture::new().service("ExSvc", "Service", r"C:\Program Files\ExereseSys\daemon.exe");
        assert!(residues(&seed, &sys).is_empty());
    }

    /// Le provider réel s'énumère sans paniquer et rend des données cohérentes :
    /// Windows a toujours des services Win32 ; les tâches peuvent être vides selon
    /// la machine. Exerce le marshalling SCM/COM en CI.
    #[test]
    fn live_provider_enumere_services_et_taches() {
        let _serial = crate::testlock::serial();
        let sys = LiveSystemObjects;
        let services = sys.services();
        assert!(!services.is_empty(), "Windows expose toujours des services Win32");
        assert!(services.iter().all(|s| !s.name.is_empty() && !s.binary.is_empty()));
        // On vérifie surtout que l'énumération COM ne panique pas ; task_info ne
        // rend une tâche que si elle porte au moins une action.
        assert!(sys.tasks().iter().all(|t| !t.actions.is_empty()));
    }
}
