//! Localitza camps de jocs Unity IL2CPP pel nom, llegint des de fora les estructures de
//! l'IL2CPP. Els noms sobreviuen a les actualitzacions del joc; el codi i els offsets, no.
//!
//! Cada camp d'una classe carregada té un `FieldInfo` al heap: punter al nom (dins de
//! `global-metadata.dat`), tipus, classe i offset. Es busca el nom i després qui hi apunta.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{Memory, pointer};
use super::scanner::{CHUNK, USER_END, scannable};
use crate::error::{AppError, AppResult};

const FIELD_PARENT: u64 = 0x10;
const FIELD_OFFSET: u64 = 0x18;
const CLASS_NAME: u64 = 0x10;

/// On són les coses dins les estructures del runtime, comptant des del punter al nom del camp.
pub(super) struct Layout {
    pub field_parent: u64,
    pub field_offset: u64,
    /// On pot ser el punter al nom dins de la classe (el primer que coincideixi)
    pub class_name: std::ops::Range<u64>,
    /// Els noms solen ser a fitxers mapejats (la metadata d'IL2CPP): es busquen primer allà
    pub names_mapped_only: bool,
}

const LAYOUT: Layout = Layout { field_parent: FIELD_PARENT, field_offset: FIELD_OFFSET, class_name: CLASS_NAME..CLASS_NAME + 8, names_mapped_only: true };
/// `static_fields` canvia de lloc segons la versió d'IL2CPP: es busca dins d'aquest rang.
const STATIC_FIELDS: std::ops::Range<u64> = 0x80..0x100;

/// Camí per noms, tots en format `Classe.camp` (sense espai de noms). Serveix per a IL2CPP i Mono.
#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct Il2cppPath {
    /// Camp estàtic on comença el camí: el singleton del joc
    pub root: String,
    /// Camps a seguir a partir de l'objecte, l'últim és el valor. `camp[0]` és el primer element
    /// d'una llista i `camp[*]` són tots (només per a trucs `value`). Al primer camp, `*` vol dir
    /// «la classe de l'objecte de l'arrel» (per si el nom de la classe està ofuscat).
    pub fields: Vec<String>,
}

/// Punt de partida i offsets d'una cadena de punters.
pub type Chain = (u64, Vec<i64>);
/// `(classe, offset, classes acceptades)` → `(on és el punter, classe de l'objecte)`
type StaticSlot = fn(&dyn Memory, u64, i32, &[u64]) -> Option<(u64, u64)>;
/// Qualsevol classe (només al primer camp)
const ANY_CLASS: &str = "*";
/// `List<T>._items` i el primer element d'un array: no canvien entre versions d'Unity
const LIST_ITEMS: i64 = 0x10;
const ARRAY_DATA: i64 = 0x20;
/// De `List<T>._items` a `List<T>._size`
const ITEMS_TO_SIZE: u64 = 8;
const ALL_ITEMS: &str = "[*]";

impl Il2cppPath {
    /// `(classe, camp, índex de la llista)` de cada pas, l'arrel primer.
    pub fn parts(&self) -> AppResult<Vec<(&str, &str, Option<u16>)>> {
        std::iter::once(&self.root)
            .chain(&self.fields)
            .enumerate()
            .map(|(i, s)| {
                let (class, field) = s.split_once('.').filter(|(class, _)| *class != ANY_CLASS || i == 1)?;
                match field.strip_suffix(']').and_then(|f| f.rsplit_once('[')) {
                    Some((list, "*")) => Some((class, list, Some(0))),
                    Some((list, n)) => Some((class, list, Some(n.parse().ok()?))),
                    None => Some((class, field, None)),
                }
            })
            .zip(std::iter::once(&self.root).chain(&self.fields))
            .map(|(part, s)| part.ok_or_else(|| AppError::InvalidValue(format!("«{s}» no és `Classe.camp`"))))
            .collect()
    }

    pub fn has_all_items(&self) -> bool {
        self.fields.iter().any(|f| f.ends_with(ALL_ITEMS))
    }

    /// Adreça del valor a cada element de `camp[*]`, a partir de la cadena del primer.
    // shortcut: només un `[*]` per camí; per a llistes dins de llistes caldria fer-ho recursiu.
    pub fn all_items(&self, mem: &dyn Memory, (start, offsets): &Chain) -> AppResult<Vec<u64>> {
        let Some(list) = self.fields.iter().position(|f| f.ends_with(ALL_ITEMS)) else {
            return Ok(vec![pointer::resolve(mem, *start, offsets)?]);
        };
        // Cada pas amb índex ocupa tres offsets: el camp, `_items` i l'element
        let element = self.fields[..=list].iter().map(|f| if f.ends_with(']') { 3 } else { 1 }).sum::<usize>() - 1;
        let mut size = [0u8; 4];
        mem.read_bytes(pointer::resolve(mem, *start, &offsets[..element])? + ITEMS_TO_SIZE, &mut size)?;
        let mut offsets = offsets.clone();
        (0..i32::from_le_bytes(size) as i64)
            .map(|i| {
                offsets[element] = ARRAY_DATA + 8 * i;
                pointer::resolve(mem, *start, &offsets)
            })
            .collect()
    }
}

pub(super) fn ptr(mem: &dyn Memory, address: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    mem.read_bytes(address, &mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

/// Recorre les regions a trossos de `CHUNK` (+ `overlap` bytes del següent) amb un fil per nucli:
/// llegir la memòria d'un altre procés és el coll d'ampolla (Mono pot tenir més d'1 GB).
pub(super) fn par_chunks(mem: &dyn Memory, regions: &[super::Region], overlap: usize, f: impl Fn(u64, &[u8], usize) + Sync) {
    let chunks: Vec<(u64, u64)> = regions
        .iter()
        .flat_map(|r| (r.base..r.end()).step_by(CHUNK).map(move |pos| (pos, r.end())))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut buf = vec![0u8; CHUNK + overlap];
                while let Some(&(pos, end)) = chunks.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let stride = (CHUNK as u64).min(end - pos) as usize;
                    let len = (stride + overlap).min((end - pos) as usize);
                    if mem.read_bytes(pos, &mut buf[..len]).is_ok() {
                        f(pos, &buf[..len], stride);
                    }
                }
            });
        }
    });
}

/// Adreces dels noms a la metadata, ordenades, amb el nom que hi ha.
fn find_names<'a>(mem: &dyn Memory, names: &[&'a str], regions: &[super::Region]) -> Vec<(u64, &'a str)> {
    let needles: Vec<(Vec<u8>, &str)> = names.iter().map(|n| ([b"\0", n.as_bytes(), b"\0"].concat(), *n)).collect();
    let overlap = needles.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    let found = std::sync::Mutex::new(Vec::new());
    par_chunks(mem, regions, overlap, |pos, buf, stride| {
        for (needle, name) in &needles {
            // Primer el byte més rar (la 1a lletra), després la resta
            let hits = (0..stride.min(buf.len().saturating_sub(needle.len() - 1)))
                .filter(|&i| buf[i + 1] == needle[1] && buf[i..i + needle.len()] == needle[..]);
            let hits: Vec<_> = hits.map(|i| (pos + i as u64 + 1, *name)).collect();
            if !hits.is_empty() {
                found.lock().unwrap().extend(hits);
            }
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_unstable();
    found
}

/// Classe i offset de cada camp, recorrent el heap a la recerca de `FieldInfo`. Només n'hi pot
/// haver més d'un amb `*`.
fn find_fields(mem: &dyn Memory, wanted: &[(&str, &str)], names: &[(u64, &str)], layout: &Layout) -> Vec<Vec<(u64, i32)>> {
    let mut out = vec![Vec::new(); wanted.len()];
    let (Some(first), Some(last)) = (names.first(), names.last()) else { return out };
    let mut check = |field_info: u64, name: &str| {
        for (i, (class, field)) in wanted.iter().enumerate() {
            if *field != name || (*class != ANY_CLASS && !out[i].is_empty()) {
                continue;
            }
            let Some(klass) = ptr(mem, field_info + layout.field_parent) else { continue };
            let is_class = |slot: u64| {
                let mut b = vec![0u8; class.len() + 1];
                ptr(mem, klass + slot).is_some_and(|name| mem.read_bytes(name, &mut b).is_ok())
                    && b[..class.len()] == *class.as_bytes()
                    && b[class.len()] == 0
            };
            let mut offset = [0u8; 4];
            if (*class == ANY_CLASS || layout.class_name.clone().step_by(8).any(is_class)) && mem.read_bytes(field_info + layout.field_offset, &mut offset).is_ok() {
                out[i].push((klass, i32::from_le_bytes(offset)));
            }
        }
    };
    let regions: Vec<_> = mem.regions(0x10000, USER_END).into_iter().filter(scannable).collect();
    let refs = std::sync::Mutex::new(Vec::new());
    par_chunks(mem, &regions, 0, |pos, buf, _| {
        for (i, q) in buf.as_chunks::<8>().0.iter().enumerate() {
            let v = u64::from_le_bytes(*q);
            // El filtre de rang estalvia la cerca binària en gairebé totes les paraules
            if v >= first.0 && v <= last.0
                && let Ok(k) = names.binary_search_by_key(&v, |n| n.0)
            {
                refs.lock().unwrap().push((pos + (i * 8) as u64, names[k].1));
            }
        }
    });
    let mut refs = refs.into_inner().unwrap();
    refs.sort_unstable(); // el resultat no ha de dependre de l'ordre dels fils
    for (at, name) in refs {
        check(at, name);
    }
    out
}

/// On és el punter del singleton (`static_fields + offset`) i la classe de l'objecte, que ha de ser
/// la mateixa de l'arrel o una d'`owners` (la del primer camp).
// shortcut: si el primer camp és heretat i l'arrel és d'una altra classe no es reconeix; caldria recórrer les classes pare.
fn static_slot(mem: &dyn Memory, klass: u64, offset: i32, owners: &[u64]) -> Option<(u64, u64)> {
    let offset = u64::try_from(offset).ok()?;
    STATIC_FIELDS.step_by(8).find_map(|o| {
        let slot = ptr(mem, klass + o)?.checked_add(offset)?;
        let object = ptr(mem, slot).filter(|object| *object != 0)?;
        let class = ptr(mem, object)?;
        (class == klass || owners.contains(&class)).then_some((slot, class))
    })
}

/// Punt de partida i offsets de la cadena. Car: uns segons sobre tota la memòria del joc.
pub fn resolve(mem: &dyn Memory, path: &Il2cppPath) -> AppResult<Chain> {
    resolve_all(mem, &[path]).remove(0)
}

/// Com [`resolve`], però tots els camins en una sola passada per la memòria.
pub fn resolve_all(mem: &dyn Memory, paths: &[&Il2cppPath]) -> Vec<AppResult<Chain>> {
    resolve_all_with(mem, paths, &LAYOUT, static_slot)
}

/// El mateix per a IL2CPP i Mono: canvien les estructures i com es troba el camp estàtic.
pub(super) fn resolve_all_with(
    mem: &dyn Memory,
    paths: &[&Il2cppPath],
    layout: &Layout,
    static_slot: StaticSlot,
) -> Vec<AppResult<Chain>> {
    if paths.is_empty() {
        return Vec::new();
    }
    if mem.pointer_size() != 8 {
        let error = AppError::InvalidValue("els camins per noms de Unity només funcionen en jocs de 64 bits".into());
        return vec![Err(error); paths.len()];
    }
    let parts: Vec<_> = paths.iter().map(|p| p.parts()).collect();
    let mut wanted: Vec<(&str, &str)> = parts.iter().flatten().flatten().map(|(class, field, _)| (*class, *field)).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut names: Vec<&str> = wanted.iter().map(|(_, f)| *f).collect();
    names.sort_unstable();
    names.dedup();
    let mut regions = mem.regions(0x10000, USER_END);
    regions.retain(|r| r.committed && r.readable && !r.guard);
    let mapped: Vec<_> = regions.iter().copied().filter(|r| r.mapped || !layout.names_mapped_only).collect();
    let mut at = find_names(mem, &names, &mapped);
    // Si la metadata està xifrada al disc, el joc la té desxifrada a memòria privada, tota junta: el
    // nom més llarg diu on és, i la resta només es busquen allà (són molts GB).
    if layout.names_mapped_only && names.iter().any(|n| !at.iter().any(|(_, found)| found == n)) {
        let longest: Vec<&str> = names.iter().copied().max_by_key(|n| n.len()).into_iter().collect();
        let hits = find_names(mem, &longest, &regions);
        regions.retain(|r| hits.iter().any(|(at, _)| (r.base..r.end()).contains(at)));
        at = find_names(mem, &names, &regions);
    }
    let found = find_fields(mem, &wanted, &at, layout);
    let field = |class: &str, field: &str| wanted.binary_search(&(class, field)).map_or(&[][..], |i| &found[i]);
    let not_loaded = |name: &str| AppError::InvalidValue(format!("Encara no s'ha carregat {name}: entra a la partida i torna-ho a provar."));

    let mut slots = std::collections::BTreeMap::new();
    let mut resolve_one = |path: &Il2cppPath, parts: &[(&str, &str, Option<u16>)]| -> AppResult<Chain> {
        let steps: Vec<_> = parts.iter().map(|(class, name, _)| field(class, name)).collect();
        if let Some(i) = steps.iter().position(|s| s.is_empty()) {
            return Err(not_loaded(&format!("{}.{}", parts[i].0, parts[i].1)));
        }
        let (klass, offset) = steps[0][0];
        let owners: Vec<u64> = steps.get(1).into_iter().flat_map(|s| s.iter().map(|(class, _)| *class)).collect();
        let slot = slots.entry((klass, offset, owners.clone())).or_insert_with(|| static_slot(mem, klass, offset, &owners));
        let (slot, object_class) = slot.ok_or_else(|| not_loaded(&path.root))?;
        let mut offsets = Vec::new();
        for (step, (_, _, index)) in steps.iter().zip(parts).skip(1) {
            let (_, offset) = step.iter().find(|(class, _)| *class == object_class).unwrap_or(&step[0]);
            offsets.push(*offset as i64);
            if let Some(i) = index {
                offsets.extend([LIST_ITEMS, ARRAY_DATA + 8 * *i as i64]);
            }
        }
        Ok((slot, offsets))
    };
    paths.iter().zip(parts).map(|(path, parts)| resolve_one(path, &parts?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::fake::FakeMemory;
    use crate::memory::{Region, WriteMode};

    /// Metadata mapejada + heap, com en un joc de debò.
    struct Game {
        metadata: FakeMemory,
        heap: FakeMemory,
    }

    impl Game {
        fn at(&self, address: u64) -> &FakeMemory {
            if address >= self.heap.base { &self.heap } else { &self.metadata }
        }
    }

    impl Memory for Game {
        fn read_bytes(&self, address: u64, buf: &mut [u8]) -> AppResult<()> {
            self.at(address).read_bytes(address, buf)
        }
        fn write_bytes(&self, address: u64, data: &[u8], mode: WriteMode) -> AppResult<()> {
            self.at(address).write_bytes(address, data, mode)
        }
        fn pointer_size(&self) -> usize {
            8
        }
        fn region(&self, address: u64) -> Option<Region> {
            self.at(address).region(address).or_else(|| (address < self.heap.base).then(|| self.heap.region(self.heap.base)).flatten())
        }
    }

    const META: u64 = 0x10000;
    const HEAP: u64 = 0x20000;

    fn field_info(g: &Game, at: u64, name: u64, klass: u64, offset: i32) {
        g.heap.put_ptr(at, name);
        g.heap.put_ptr(at + FIELD_PARENT, klass);
        g.heap.put(at + FIELD_OFFSET, &offset.to_le_bytes());
    }

    fn class(g: &Game, at: u64, name: u64) {
        g.heap.put_ptr(at + CLASS_NAME, name);
    }

    /// Sessió (singleton, +0x30 = món) → Món (+0x48 = moneder) → Moneder (+0x10 = saldo).
    fn game() -> Game {
        let mut metadata = FakeMemory::new(META, 0x100, 8);
        metadata.mapped = true;
        metadata.writable = false;
        let g = Game { metadata, heap: FakeMemory::new(HEAP, 0x1000, 8) };
        for (at, s) in [(0x10u64, "Session"), (0x20, "Instance"), (0x30, "world"), (0x40, "World"), (0x50, "wallets"), (0x60, "Wallet"), (0x70, "Balance"), (0x80, "Other")] {
            g.metadata.put(META + at, s.as_bytes());
        }
        let (session, world, wallet, other) = (HEAP + 0x100, HEAP + 0x200, HEAP + 0x300, HEAP + 0x400);
        class(&g, session, META + 0x10);
        class(&g, world, META + 0x40);
        class(&g, wallet, META + 0x60);
        class(&g, other, META + 0x80);
        field_info(&g, HEAP + 0x500, META + 0x20, session, 8);
        field_info(&g, HEAP + 0x520, META + 0x30, session, 0x30);
        field_info(&g, HEAP + 0x540, META + 0x50, other, 0x99); // mateix nom, una altra classe
        field_info(&g, HEAP + 0x560, META + 0x50, world, 0x48);
        field_info(&g, HEAP + 0x580, META + 0x70, wallet, 0x10);
        // static_fields de Session a +0x98; el singleton, 8 bytes més enllà
        g.heap.put_ptr(session + 0x98, HEAP + 0x600);
        let (obj, world_obj, wallet_obj) = (HEAP + 0x700, HEAP + 0x800, HEAP + 0x900);
        g.heap.put_ptr(HEAP + 0x608, obj);
        g.heap.put_ptr(obj, session);
        g.heap.put_ptr(obj + 0x30, world_obj);
        g.heap.put_ptr(world_obj + 0x48, wallet_obj);
        g.heap.put(wallet_obj + 0x10, &[7; 4]);
        g
    }

    fn path() -> Il2cppPath {
        Il2cppPath { root: "Session.Instance".into(), fields: vec!["Session.world".into(), "World.wallets".into(), "Wallet.Balance".into()] }
    }

    #[test]
    fn follows_names_to_the_value() {
        let g = game();
        let (start, offsets) = resolve(&g, &path()).unwrap();
        assert_eq!((start, offsets.as_slice()), (HEAP + 0x608, [0x30, 0x48, 0x10].as_slice()));
        assert_eq!(pointer::resolve(&g, start, &offsets).unwrap(), HEAP + 0x910);
    }

    /// La metadata al heap (xifrada al disc), l'arrel és un objecte d'una altra classe amb el nom
    /// ofuscat, i el valor és dins del segon element d'una llista.
    #[test]
    fn follows_private_names_an_obfuscated_root_class_and_a_list() {
        let m = FakeMemory::new(META, 0x1000, 8);
        for (at, s) in [(0x10u64, "Game"), (0x20, "World"), (0x30, "bl"), (0x40, "tools"), (0x50, "Tool"), (0x60, "damage"), (0x70, "Other")] {
            m.put(META + at, s.as_bytes());
        }
        let (game, world, tool, other) = (META + 0x100, META + 0x200, META + 0x300, META + 0x400);
        let field = |at: u64, name: u64, klass: u64, offset: i32| {
            m.put_ptr(META + at, META + name);
            m.put_ptr(META + at + FIELD_PARENT, klass);
            m.put(META + at + FIELD_OFFSET, &offset.to_le_bytes());
        };
        for (class, name) in [(game, 0x10), (world, 0x30), (tool, 0x50), (other, 0x70)] {
            m.put_ptr(class + CLASS_NAME, META + name);
        }
        field(0x500, 0x20, game, 8);
        field(0x520, 0x40, other, 0x99); // abans que el bo: `*` ha de triar per la classe de l'objecte
        field(0x540, 0x40, world, 0x18);
        field(0x560, 0x60, tool, 0x1C);
        m.put_ptr(game + 0x98, META + 0x600);
        let (object, list, array, second) = (META + 0x700, META + 0x800, META + 0x900, META + 0xA00);
        m.put_ptr(META + 0x608, object);
        m.put_ptr(object, world);
        m.put_ptr(object + 0x18, list);
        m.put_ptr(list + 0x10, array);
        m.put_ptr(array + 0x28, second);
        let first = META + 0xB00;
        m.put_ptr(array + 0x20, first);
        m.put(list + 0x18, &2i32.to_le_bytes());

        let damage = Il2cppPath { root: "Game.World".into(), fields: vec!["*.tools[1]".into(), "Tool.damage".into()] };
        let missing = Il2cppPath { root: "Game.World".into(), fields: vec!["*.nope".into()] };
        let found = resolve_all(&m, &[&missing, &damage]);
        assert!(found[0].is_err(), "un camí dolent no espatlla els altres");
        let (start, offsets) = found[1].as_ref().unwrap();
        assert_eq!(pointer::resolve(&m, *start, offsets).unwrap(), second + 0x1C);
        let all = Il2cppPath { root: "Game.World".into(), fields: vec!["*.tools[*]".into(), "Tool.damage".into()] };
        assert_eq!(all.all_items(&m, &resolve(&m, &all).unwrap()).unwrap(), [first + 0x1C, second + 0x1C]);
        assert_eq!(damage.all_items(&m, found[1].as_ref().unwrap()).unwrap(), [second + 0x1C], "sense `[*]`, només el seu");
        for bad in ["Tool.x[a]", "*.x"] {
            assert!(Il2cppPath { root: "Game.World".into(), fields: vec!["*.tools".into(), bad.into()] }.parts().is_err(), "{bad}");
        }
    }

    #[test]
    fn explains_what_is_not_loaded_yet() {
        let g = game();
        g.heap.put_ptr(HEAP + 0x608, 0); // el singleton encara no existeix
        assert!(resolve(&g, &path()).unwrap_err().to_string().contains("Session.Instance"));
        let missing = Il2cppPath { root: "Session.Instance".into(), fields: vec!["Session.nope".into()] };
        assert!(resolve(&game(), &missing).unwrap_err().to_string().contains("Session.nope"));
        assert!(Il2cppPath { root: "sensepunt".into(), fields: vec![] }.parts().is_err());
    }
}
