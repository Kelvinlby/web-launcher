import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { get } from "../api.ts";
import { count } from "../format.ts";
import { Icon } from "../icons.tsx";
import { Button, Empty, ErrorText, Link, Loading, Page, SearchField, Tile } from "../parts.tsx";
import { InstallDialog } from "../plan.tsx";
import { go, place } from "../router.ts";
import { Select } from "../select.tsx";
import { status, useAction } from "../state.ts";
import type { Hit, SearchResult } from "../types.ts";

/** Modrinth's categories for mods. */
export const categories: Record<string, string> = {
  optimization: "Performance",
  utility: "Utility",
  decoration: "Decoration",
  "game-mechanics": "Game mechanics",
  equipment: "Equipment",
  storage: "Storage",
  management: "Inventory management",
  mobs: "Mobs",
  worldgen: "World generation",
  adventure: "Adventure",
  technology: "Technology",
  magic: "Magic",
  food: "Food",
  transportation: "Transportation",
  social: "Social",
  economy: "Economy",
  minigame: "Minigame",
  library: "Library",
  cursed: "Cursed",
};
const categoryChoices = [{ value: "", label: "All categories" }, ...Object.entries(categories).map(([value, label]) => ({ value, label }))];
const sortChoices = [{ value: "relevance", label: "Best match" }, { value: "downloads", label: "Most downloads" }, { value: "updated", label: "Recently updated" }];

// The last search stays, so that coming back from a mod shows the same list at the same place.
const last = signal<{ key: string; total: number; hits: Hit[] } | null>(null);

export function markInstalled(projects: string[]) {
  if (last.value) last.value = { ...last.value, hits: last.value.hits.map((h) => (projects.includes(h.project) ? { ...h, installed: true } : h)) };
}

export function Browse() {
  const params = new URLSearchParams(place.value.search);
  const q = params.get("q") ?? "";
  const category = params.get("category") ?? "";
  const sort = params.get("sort") ?? (q ? "relevance" : "downloads");
  const [typed, setTyped] = useState(q);
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState(0);
  const [installing, setInstalling] = useState<Hit | null>(null);

  const query = (offset: number) => `/api/modrinth/search?${new URLSearchParams({ q, category, sort, offset: String(offset) })}`;
  const key = query(0);
  const result = last.value?.key === key ? last.value : null;

  const change = (to: Record<string, string>) => {
    const next = new URLSearchParams(location.search);
    for (const [name, value] of Object.entries(to)) value ? next.set(name, value) : next.delete(name);
    go(`/mods/browse${next.size ? `?${next}` : ""}`, { replace: true });
  };

  useEffect(() => {
    if (typed.trim() === q) return;
    const timer = setTimeout(() => change({ q: typed.trim() }), 350);
    return () => clearTimeout(timer);
  }, [typed]);

  useEffect(() => {
    if (last.value?.key === key) return;
    let current = true;
    setError(null);
    get<SearchResult>(key).then(
      (r) => current && (last.value = { key, ...r }),
      (e: Error) => current && setError(e.message),
    );
    return () => {
      current = false;
    };
  }, [key, asked]);

  const more = useAction(async () => {
    const next = await get<SearchResult>(query(result!.hits.length));
    if (last.value?.key !== key) return;
    // The list may have moved between the two requests.
    const known = new Set(last.value.hits.map((h) => h.project));
    last.value = { key, total: next.hits.length ? next.total : known.size, hits: [...last.value.hits, ...next.hits.filter((h) => !known.has(h.project))] };
  });

  return (
    <Page title="Browse mods" lead={`From Modrinth. Only mods that work with Fabric ${status.value ? `and Minecraft ${status.value.version}` : ""} are shown.`} back={{ href: "/mods", text: "Your mods" }}>
      <form class="toolbar" role="search" onSubmit={(e) => (e.preventDefault(), change({ q: typed.trim() }))}>
        <SearchField label="Search Modrinth" value={typed} onInput={setTyped} />
        <Select aria-label="Category" value={category} onChange={(category) => change({ category })} choices={categoryChoices} />
        <Select aria-label="Sort by" value={sort} onChange={(sort) => change({ sort })} choices={sortChoices} />
      </form>
      <p class="sr" role="status">{result ? `${result.total} mods found` : ""}</p>

      {!result ? <Loading error={error} retry={() => setAsked(asked + 1)} rows={7} /> : result.hits.length === 0 ? (
        <Empty icon="search" title="Nothing found" action={<Button onClick={() => {
          setTyped("");
          change({ q: "", category: "" });
        }}>Clear the search</Button>}>Try fewer or other words. A mod may also not support this version of Minecraft yet.</Empty>
      ) : (
        <>
          <ul class="list hits">
            {result.hits.map((hit) => (
              <li class="row" key={hit.project}>
                <Tile name={hit.title} icon={hit.icon} big />
                <div class="row-main">
                  <div class="row-title">
                    <Link href={`/mods/browse/${encodeURIComponent(hit.slug)}`} class="stretched">{hit.title}</Link>
                    <small>by {hit.author}</small>
                  </div>
                  <p class="clip two">{hit.description}</p>
                  <small class="meta">
                    <span><Icon name="download" /> {count(hit.downloads)}<span class="sr"> downloads</span></span>
                    {hit.categories.filter((c) => c in categories).slice(0, 3).map((c) => <span key={c}>{categories[c]}</span>)}
                  </small>
                </div>
                <div class="row-end">
                  {hit.installed ? <span class="installed"><Icon name="check" /> Installed</span> : <Button aria-label={`Install ${hit.title}`} onClick={() => setInstalling(hit)}>Install</Button>}
                </div>
              </li>
            ))}
          </ul>
          <ErrorText>{more.error}</ErrorText>
          {result.hits.length < result.total && <div class="more"><Button pending={more.pending} onClick={() => void more.run()}>Show more</Button><small>{result.hits.length} of {new Intl.NumberFormat("en").format(result.total)}</small></div>}
        </>
      )}
      {installing && <InstallDialog project={installing.project} title={installing.title} onClose={() => setInstalling(null)} />}
    </Page>
  );
}
