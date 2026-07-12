//! Objets système : services (SCM) et tâches planifiées (planificateur) dont
//! l'exécutable vit DANS le dossier d'installation. Ce lien est le seul retenu —
//! jamais un match de nom : retirer un service parce qu'il ressemble au nom de
//! l'app casserait la machine. Sans dossier d'installation résolu, on ne cherche
//! pas (rien de sûr où rattacher).
//!
//! Lecture seule et via l'API officielle uniquement (jamais le registre brut).
//! L'énumération des tâches (COM) initialise COM le temps du scan.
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

use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind};
use crate::inventory::parse_command_exe;

pub fn find(ctx: &Context, out: &mut Vec<Candidate>) {
    if ctx.install_dir.is_none() {
        return;
    }
    find_services(ctx, out);

    let _com = Com::init();
    find_tasks(ctx, out);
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

// --- Services (SCM) ---------------------------------------------------------

fn find_services(ctx: &Context, out: &mut Vec<Candidate>) {
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ENUMERATE_SERVICE)
        else {
            return;
        };
        for svc in enumerate_services(scm) {
            let Some(bin) = service_binary(scm, &svc.name) else {
                continue;
            };
            if let Some(exe) = binary_inside(ctx, &bin) {
                let label = if svc.display.is_empty() { svc.name.clone() } else { svc.display.clone() };
                add(
                    out,
                    ResidueKind::Service,
                    svc.name,
                    label,
                    format!("Service Windows dont l'exécutable est dans le dossier d'installation : {exe}."),
                );
            }
        }
        let _ = CloseServiceHandle(scm);
    }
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

fn find_tasks(ctx: &Context, out: &mut Vec<Candidate>) {
    unsafe {
        let Ok(service) = CoCreateInstance::<_, ITaskService>(&TaskScheduler, None, CLSCTX_ALL)
        else {
            return;
        };
        let empty = VARIANT::default();
        if service.Connect(&empty, &empty, &empty, &empty).is_err() {
            return;
        }
        let Ok(root) = service.GetFolder(&BSTR::from("\\")) else {
            return;
        };
        walk_folder(&root, ctx, out);
    }
}

unsafe fn walk_folder(folder: &ITaskFolder, ctx: &Context, out: &mut Vec<Candidate>) {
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
                    inspect_task(&task, ctx, out);
                }
            }
        }
    }
    if let Ok(subs) = folder.GetFolders(0) {
        if let Ok(count) = subs.Count() {
            for i in 1..=count {
                if let Ok(sub) = subs.get_Item(&variant_index(i)) {
                    walk_folder(&sub, ctx, out);
                }
            }
        }
    }
}

unsafe fn inspect_task(task: &IRegisteredTask, ctx: &Context, out: &mut Vec<Candidate>) {
    let Ok(def) = task.Definition() else {
        return;
    };
    let Ok(actions) = def.Actions() else {
        return;
    };
    let mut count = 0i32;
    if actions.Count(&mut count).is_err() {
        return;
    }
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
        if let Some(exe) = binary_inside(ctx, &path.to_string()) {
            let full = task.Path().map(|b| b.to_string()).unwrap_or_default();
            let name = task.Name().map(|b| b.to_string()).unwrap_or_else(|_| full.clone());
            add(
                out,
                ResidueKind::ScheduledTask,
                full,
                name,
                format!("Tâche planifiée dont l'action exécute un fichier du dossier d'installation : {exe}."),
            );
            return;
        }
    }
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
