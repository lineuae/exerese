//! Le signataire Authenticode d'un fichier — le sujet du certificat qui l'a
//! signé — lu sans WinVerifyTrust : `CryptQueryObject` extrait le PKCS#7
//! embarqué, `CryptMsgGetParam` en tire l'identité du signataire (émetteur +
//! numéro de série), `CertFindCertificateInStore` retrouve son certificat dans
//! le magasin du message, et `CertGetNameStringW` en lit le nom lisible. C'est
//! le chemin qui contourne `WTHelperGetProvSignerFromChain`, absent de
//! `windows` 0.61 (cf. la note windows-rs).
//!
//! On lit l'**identité** portée par la signature embarquée, pas la validité
//! complète de la chaîne de confiance (WinVerifyTrust reste un durcissement
//! possible). Pour un veto — qui *protège* un fichier du retrait — c'est le bon
//! sens de prudence : au pire on épargne un fichier de trop, jamais l'inverse.
//! Beaucoup de fichiers système sont d'ailleurs signés par catalogue (`.cat`),
//! sans signature embarquée : ce veto complète la propriété TrustedInstaller,
//! il ne la remplace pas.

use std::ffi::c_void;

use windows::Win32::Security::Cryptography::{
    CertCloseStore, CertFindCertificateInStore, CertFreeCertificateContext, CertGetNameStringW,
    CryptMsgClose, CryptMsgGetParam, CryptQueryObject, CERT_CONTEXT, CERT_FIND_SUBJECT_CERT,
    CERT_INFO, CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
    CERT_QUERY_ENCODING_TYPE, CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE,
    CMSG_SIGNER_CERT_INFO_PARAM, HCERTSTORE,
};

/// Le nom du signataire (sujet du certificat) si le fichier porte une signature
/// Authenticode embarquée lisible, sinon `None` (non signé, signé par catalogue,
/// illisible ou absent).
pub fn signer(path: &str) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut encoding = CERT_QUERY_ENCODING_TYPE::default();
    let mut store = HCERTSTORE(std::ptr::null_mut());
    let mut msg: *mut c_void = std::ptr::null_mut();

    unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            wide.as_ptr() as *const c_void,
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            Some(&mut encoding),
            None,
            None,
            Some(&mut store),
            Some(&mut msg),
            None,
        )
        .ok()?;

        let subject = signer_name(msg, store, encoding);

        let _ = CryptMsgClose(Some(msg));
        let _ = CertCloseStore(Some(store), 0);
        subject
    }
}

unsafe fn signer_name(
    msg: *mut c_void,
    store: HCERTSTORE,
    encoding: CERT_QUERY_ENCODING_TYPE,
) -> Option<String> {
    // Deux appels : la taille du CERT_INFO du signataire, puis sa lecture dans un
    // tampon **aligné** (il porte des pointeurs vers ses propres blobs — un
    // `Vec<u8>` réinterprété serait mal aligné).
    let mut size = 0u32;
    CryptMsgGetParam(msg, CMSG_SIGNER_CERT_INFO_PARAM, 0, None, &mut size).ok()?;
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    CryptMsgGetParam(
        msg,
        CMSG_SIGNER_CERT_INFO_PARAM,
        0,
        Some(buf.as_mut_ptr() as *mut c_void),
        &mut size,
    )
    .ok()?;
    let cert_info = buf.as_ptr() as *const CERT_INFO;

    let ctx =
        CertFindCertificateInStore(store, encoding, 0, CERT_FIND_SUBJECT_CERT, Some(cert_info as *const c_void), None);
    if ctx.is_null() {
        return None;
    }
    let subject = cert_display_name(ctx);
    let _ = CertFreeCertificateContext(Some(ctx));
    subject
}

unsafe fn cert_display_name(ctx: *const CERT_CONTEXT) -> Option<String> {
    // Premier appel (tampon absent) : la longueur, terminateur compris.
    let len = CertGetNameStringW(ctx, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, None);
    if len <= 1 {
        return None;
    }
    let mut name = vec![0u16; len as usize];
    CertGetNameStringW(ctx, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut name));
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let subject = String::from_utf16_lossy(&name[..end]);
    (!subject.trim().is_empty()).then_some(subject)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fichier_absent_ou_non_signe_rend_none() {
        assert!(signer(r"C:\introuvable\vraiment\nulle-part.exe").is_none());
        let dir = std::env::temp_dir().join(format!("exerese-sig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let unsigned = dir.join("faux.exe");
        std::fs::write(&unsigned, b"MZ pas une vraie signature").unwrap();
        assert!(signer(&unsigned.to_string_lossy()).is_none(), "un exe bidon n'est pas signé");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Sur un binaire système à signature **embarquée**, le signataire doit être
    /// Microsoft. Beaucoup de fichiers Windows sont signés par catalogue (aucune
    /// signature embarquée) : si aucun candidat n'en porte, on passe (le veto
    /// n'en dépend pas — TrustedInstaller couvre ceux-là).
    #[test]
    fn lit_le_signataire_microsoft_si_embarque() {
        let candidates = [
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            r"C:\Windows\explorer.exe",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Windows\System32\notepad.exe",
            r"C:\Windows\System32\taskmgr.exe",
        ];
        for path in candidates {
            if let Some(subject) = signer(path) {
                println!("{path} → signé « {subject} »");
                assert!(
                    subject.to_lowercase().starts_with("microsoft"),
                    "un binaire système embarqué doit être signé Microsoft, lu « {subject} »"
                );
                return;
            }
        }
        println!("aucun binaire système à signature embarquée trouvé — test ignoré");
    }
}
