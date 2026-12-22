import { useEffect, useMemo, useState } from "preact/hooks";
import { get } from "../api.ts";
import { ago, count } from "../format.ts";
import { Icon } from "../icons.tsx";
import { markdown } from "../markdown.ts";
import { Button, Link, Loading, Page, Section, Tile } from "../parts.tsx";
import { InstallDialog } from "../plan.tsx";
import { mods, useAction, useResource } from "../state.ts";
import type { Project } from "../types.ts";

export function ProjectPage({ id }: { id: string }) {
  const [project, setProject] = useState<Project | null>(null);
  const [version, setVersion] = useState<{ id?: string } | null>(null);
  const [all, setAll] = useState(false);
  const installed = useResource(mods)?.mods.find((m) => m.source && project && m.source.project === project.project);
  const load = useAction(async () => setProject(await get<Project>(`/api/modrinth/project/${encodeURIComponent(id)}`)));
  useEffect(() => void load.run(), [id]);
  useEffect(() => {
    if (project) document.title = `${project.title} · Web Launcher`;
  }, [project]);
  const body = useMemo(() => (project ? markdown(project.body) : null), [project]);
  const back = { href: "/mods/browse", text: "Browse mods" };

  if (!project) return <Page title="Mod" back={back}><Loading error={load.error} retry={() => void load.run()} /></Page>;
  const versions = all ? project.versions : project.versions.slice(0, 3);
  return (
    <Page title={project.title} lead={project.description} back={back}
      actions={installed ? <Link class="btn" href="/mods"><Icon name="check" /> Installed</Link> : <Button kind="primary" icon="download" disabled={!project.versions.length} onClick={() => setVersion({})}>Install</Button>}>
      <div class="project">
        <div class="project-side">
          <Tile name={project.title} icon={project.icon} big />
          <dl>
            <div><dt>Downloads</dt><dd>{count(project.downloads)}</dd></div>
            {project.license && <div><dt>Licence</dt><dd>{project.license}</dd></div>}
            {installed && <div><dt>Installed</dt><dd>{installed.version}</dd></div>}
          </dl>
          {/^https:\/\//.test(project.url) && <a href={project.url} target="_blank" rel="noopener noreferrer">View on Modrinth <Icon name="open" /></a>}
        </div>
        <div class="project-main">
          <Section title="Versions for this game">
            {project.versions.length === 0 ? <p>There is no version for this game yet.</p> : (
              <ul class="list versions">
                {versions.map((v) => {
                  const current = installed?.source?.versionId === v.id;
                  return (
                    <li class="row" key={v.id}>
                      <div class="row-main">
                        <div class="row-title"><strong>{v.version}</strong>{v.type !== "release" && <small class="tag warn">{v.type}</small>}</div>
                        <small>{ago(v.published)} · {count(v.downloads)} downloads</small>
                      </div>
                      <div class="row-end">
                        {current ? <span class="installed"><Icon name="check" /> Installed</span> : <Button aria-label={`Install version ${v.version}`} onClick={() => setVersion({ id: v.id })}>{installed ? "Switch to this" : "Install"}</Button>}
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
            {!all && project.versions.length > 3 && <Button kind="quiet" onClick={() => setAll(true)}>Show all {project.versions.length}</Button>}
          </Section>
          <Section title="About">
            <div class="prose">{body}</div>
          </Section>
        </div>
      </div>
      {version && <InstallDialog project={project.project} title={project.title} versionId={version.id} onClose={() => setVersion(null)} />}
    </Page>
  );
}
