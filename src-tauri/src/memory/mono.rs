//! Localitza camps de jocs Unity Mono pel nom, llegint des de fora les estructures de Mono
//! (sense injectar res ni cridar l'API de Mono). Mateixa idea que [`super::il2cpp`]:
//!
//! - `MonoClassField` = `{ type, name, parent, offset }`: es busca qui apunta al nom del camp.
//! - Els noms són al heap de strings de l'assemblat, que Unity copia a memòria privada.
//! - Els objectes comencen amb un punter a la `MonoVTable`, que comença amb la classe.
//! - Els camps estàtics són en un bloc a part que la `MonoVTable` assenyala després dels mètodes.

use super::Memory;
use super::il2cpp::{Chain, Il2cppPath, Layout, par_chunks, ptr, resolve_all_with};
use super::scanner::{USER_END, scannable};
use crate::error::AppResult;

const LAYOUT: Layout = Layout {
    field_parent: 0x8,
    field_offset: 0x10,
    // `MonoClass.name` és a 0x48 a les versions de Unity actuals; es busca a prop per si de cas
    class_name: 0x30..0x80,
    names_mapped_only: false,
};
/// Fins on es busca el bloc d'estàtics dins de la vtable (va després dels mètodes: com més
/// mètodes, més lluny).
const VTABLE_SPAN: u64 = 0x2000;

/// Punt de partida i offsets de cada cadena. Car: uns segons sobre tota la memòria del joc.
pub fn resolve_all(mem: &dyn Memory, paths: &[&Il2cppPath]) -> Vec<AppResult<Chain>> {
    resolve_all_with(mem, paths, &LAYOUT, static_slot)
}

/// Adreces que contenen `klass`: les `MonoVTable` hi són (comencen amb la classe), però la
/// classe no sempre les apunta (`runtime_info` canvia de lloc o és buit segons la versió).
fn refs_to(mem: &dyn Memory, klass: u64) -> Vec<u64> {
    let regions: Vec<_> = mem.regions(0x10000, USER_END).into_iter().filter(scannable).collect();
    let out = std::sync::Mutex::new(Vec::new());
    par_chunks(mem, &regions, 0, |pos, buf, _| {
        let hits = buf.as_chunks::<8>().0.iter().enumerate().filter(|(_, q)| u64::from_le_bytes(**q) == klass);
        let hits: Vec<u64> = hits.map(|(i, _)| pos + 8 * i as u64).collect();
        if !hits.is_empty() {
            out.lock().unwrap().extend(hits);
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort_unstable();
    out
}

/// On és el punter del singleton: `estàtics + offset`, on hi ha un objecte de la mateixa classe.
// shortcut: només arrels singleton (l'objecte és de la classe del camp); per a altres caldria buscar la vtable de la classe del primer camp.
fn static_slot(mem: &dyn Memory, klass: u64, offset: i32, _owners: &[u64]) -> Option<(u64, u64)> {
    let offset = u64::try_from(offset).ok()?;
    // `element_class` (+0) apunta a la mateixa classe: no és cap vtable
    refs_to(mem, klass).into_iter().filter(|vt| *vt != klass).find_map(|vt| {
        let end = mem.region(vt)?.end().min(vt + VTABLE_SPAN);
        let mut buf = vec![0u8; (end - vt) as usize];
        mem.read_bytes(vt, &mut buf).ok()?;
        buf.as_chunks::<8>().0.iter().find_map(|q| {
            let statics = u64::from_le_bytes(*q);
            let slot = statics.checked_add(offset).filter(|_| statics >= 0x10000 && statics % 8 == 0)?;
            let object = ptr(mem, slot)?;
            (object != 0 && object != vt && ptr(mem, object) == Some(vt)).then_some((slot, klass))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::fake::FakeMemory;
    use crate::memory::pointer;

    fn resolve(mem: &dyn Memory, path: &Il2cppPath) -> AppResult<Chain> {
        resolve_all(mem, &[path]).remove(0)
    }

    /// Les regions es recorren des de 0x10000
    const HEAP: u64 = 0x10000;

    /// Un camp: `{ type, name, parent, offset }`.
    fn field(m: &FakeMemory, at: u64, name: u64, klass: u64, offset: i32) {
        m.put_ptr(at + 8, name);
        m.put_ptr(at + 0x10, klass);
        m.put(at + 0x18, &offset.to_le_bytes());
    }

    /// Input (singleton, +0x58 = veta premuda) → Vein (+0x7C = duresa). Tot al heap privat.
    fn game() -> FakeMemory {
        let m = FakeMemory::new(HEAP, 0x3000, 8);
        for (at, s) in [(0x10u64, "Input"), (0x20, "<Instance>k__BackingField"), (0x40, "pressedVein"), (0x50, "Vein"), (0x60, "hardness"), (0x70, "Other")] {
            m.put(HEAP + at, s.as_bytes());
        }
        let (input, vein, other) = (HEAP + 0x100, HEAP + 0x200, HEAP + 0x300);
        m.put_ptr(input, input); // element_class
        m.put_ptr(input + 0x48, HEAP + 0x10);
        m.put_ptr(vein + 0x48, HEAP + 0x50);
        m.put_ptr(other + 0x48, HEAP + 0x70);
        field(&m, HEAP + 0x400, HEAP + 0x20, input, 0x8); // estàtic: offset dins del bloc d'estàtics
        field(&m, HEAP + 0x420, HEAP + 0x40, input, 0x58);
        field(&m, HEAP + 0x440, HEAP + 0x60, other, 0x99); // mateix nom, una altra classe
        field(&m, HEAP + 0x460, HEAP + 0x60, vein, 0x7C);
        // runtime_info (+0xC8) → { max_domain, vtables[] } → vtable (no s'hi confia: es busca qui apunta la classe)
        let (info, vt, statics) = (HEAP + 0x500, HEAP + 0x600, HEAP + 0x700);
        m.put_ptr(input + 0xC8, info);
        m.put(info, &1u16.to_le_bytes());
        m.put_ptr(info + 0x10, vt);
        m.put_ptr(vt, input);
        m.put_ptr(vt + 0x40, 0x7FF0_0000_1000); // un mètode (codi): no es pot llegir
        m.put_ptr(vt + 0x58, statics);
        let (obj, vein_obj) = (HEAP + 0x800, HEAP + 0x900);
        m.put_ptr(statics + 0x8, obj);
        m.put_ptr(obj, vt);
        m.put_ptr(obj + 0x58, vein_obj);
        m.put(vein_obj + 0x7C, &40i32.to_le_bytes());
        m
    }

    fn path() -> Il2cppPath {
        Il2cppPath { root: "Input.<Instance>k__BackingField".into(), fields: vec!["Input.pressedVein".into(), "Vein.hardness".into()] }
    }

    #[test]
    fn follows_names_to_the_value() {
        let m = game();
        let (start, offsets) = resolve(&m, &path()).unwrap();
        assert_eq!((start, offsets.as_slice()), (HEAP + 0x708, [0x58, 0x7C].as_slice()));
        assert_eq!(pointer::resolve(&m, start, &offsets).unwrap(), HEAP + 0x97C);
    }

    #[test]
    fn explains_what_is_not_loaded_yet() {
        let m = game();
        m.put_ptr(HEAP + 0x708, 0); // el singleton encara no existeix
        assert!(resolve(&m, &path()).unwrap_err().to_string().contains("Input.<Instance>k__BackingField"));
        let missing = Il2cppPath { root: "Input.<Instance>k__BackingField".into(), fields: vec!["Input.nope".into()] };
        assert!(resolve(&game(), &missing).unwrap_err().to_string().contains("Input.nope"));
    }
}

/// Prova amb el joc obert (només llegeix): `cargo test -p trainer-lab --lib reads_minemergematic -- --ignored --nocapture`
#[cfg(all(test, windows))]
#[test]
#[ignore]
fn reads_minemergematic() {
    use super::pointer;
    use super::process::{Process, list_processes};
    let pid = list_processes().unwrap().into_iter().find(|p| p.name.eq_ignore_ascii_case("MineMergeMatic.exe")).expect("obre el joc").pid;
    let game = Process::open(pid).unwrap();
    let t = std::time::Instant::now();
    let gold = Il2cppPath { root: "CurrencyManager.<Instance>k__BackingField".into(), fields: vec!["CurrencyManager.gold".into()] };
    let (start, offsets) = resolve_all(&game, &[&gold]).remove(0).unwrap();
    let mut b = [0u8; 8];
    game.read_bytes(pointer::resolve(&game, start, &offsets).unwrap(), &mut b).unwrap();
    eprintln!("or = {} ({offsets:x?}, {:?})", i64::from_le_bytes(b), t.elapsed());
    let vein = Il2cppPath {
        root: "MineMergeInput.<Instance>k__BackingField".into(),
        fields: vec!["MineMergeInput.pressedVein".into(), "OreVein.hardness".into()],
    };
    let (start, offsets) = resolve_all(&game, &[&vein]).remove(0).unwrap();
    eprintln!("veta premuda: {:?} ({offsets:x?})", pointer::resolve(&game, start, &offsets));
}
