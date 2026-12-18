import { useEffect, useState } from "react";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { errorMessage, installGameMod, listGameMods, type GameModView } from "../../lib/ipc";

/** Mods que s'instal·len dins del joc, per als jocs on un trainer de memòria no serveix. */
export function GameModList() {
  const [mods, setMods] = useState<GameModView[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    listGameMods().then(setMods, (e) => setError(errorMessage(e)));
  }, []);

  const install = async (id: string) => {
    setBusy(id);
    setError(null);
    try {
      setMods(await installGameMod(id));
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className="rounded-xl border border-line bg-panel">
      <header className="flex flex-wrap items-center gap-3 border-b border-line p-3">
        <h2 className="font-semibold">Mods de joc</h2>
        <span className="text-sm text-muted">S'instal·len dins del joc. Reinicia'l perquè els carregui.</span>
      </header>
      {error && <p className="p-3 text-sm text-bad">{error}</p>}
      <ul className="divide-y divide-line/60">
        {mods.map((m) => (
          <li key={m.id} className="flex flex-wrap items-center gap-3 px-3 py-2 text-sm">
            <span className="font-medium">{m.name}</span>
            {m.keys.map(([key, action]) => (
              <span key={key} className="text-muted">
                <kbd className="font-mono text-ink">{key}</kbd> {action}
              </span>
            ))}
            <span className="ml-auto flex items-center gap-2">
              {!m.gameDir ? (
                <Badge>joc no instal·lat</Badge>
              ) : m.installed ? (
                <Badge tone="ok">instal·lat</Badge>
              ) : (
                <Button variant="primary" disabled={busy === m.id} onClick={() => void install(m.id)}>
                  {busy === m.id ? "Instal·lant…" : "Instal·la"}
                </Button>
              )}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}
