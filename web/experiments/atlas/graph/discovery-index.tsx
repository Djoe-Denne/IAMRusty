import { useState } from "react";
import { catalogue, type Project } from "./catalogue";

const categories = catalogue.categories.map(category => {
  const projects = catalogue.projects.filter(project => project.record.categoryId === category.id);
  const families = [...new Set(projects.map(p => p.record.themeId))].map(id => ({
    id, name: catalogue.families.get(id)?.label ?? id, projects: projects.filter(project => project.record.themeId === id),
  })).sort((a, b) => a.name.localeCompare(b.name, "fr"));
  return { ...category, count: projects.length, families };
});

export function CategoryIndex({ active, open }: { active: Project | undefined; open: (id: string) => void }) {
  const [categoryId, setCategory] = useState(active?.record.categoryId ?? null);
  const [familyId, setFamily] = useState(active?.record.themeId ?? null);
  const category = categories.find(c => c.id === categoryId);
  const family = category?.families.find(f => f.id === familyId);

  function choose(id: string | null, theme: string | null = null) {
    setCategory(id);
    setFamily(theme);
  }

  return <section aria-label="Explorer par catégories">
    <nav className="discovery-category-path" aria-label="Adresse par catégories">
      {category ? <button onClick={() => { choose(null); }}>Catégories</button> : <span aria-current="page">Catégories</span>}
      {category && (family ? <button onClick={() => { choose(category.id); }}>{category.label}</button>
        : <span aria-current="page">{category.label}</span>)}
      {family && <span aria-current="page">{family.name}</span>}
    </nav>
    <ul className="graph-list">
      {family ? family.projects.map(p => <li key={p.id}><button aria-current={p.id === active?.id ? "true" : undefined}
        onClick={() => { open(p.id); }}>{p.name}<small>{catalogue.classes[p.classification]?.label}</small></button></li>) :
        category ? category.families.map(f => <li key={f.id}>
          <button onClick={() => { choose(category.id, f.id); }}>{f.name}<small>{f.projects.length} projets</small></button></li>) :
          categories.map(c => <li key={c.id}><button onClick={() => {
            choose(c.id, c.families.length === 1 ? c.families[0]?.id ?? null : null);
          }}>{c.label}<small>{c.families.length} familles · {c.count} projets</small></button></li>)}
    </ul>
    <p>Cette lecture organise l’Index. Les projets gardent la même adresse sur la carte des proximités.</p>
  </section>;
}
