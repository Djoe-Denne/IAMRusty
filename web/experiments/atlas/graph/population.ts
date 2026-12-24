export const starCountPerProject = 50_000;
const maximumStars = 1_000_000;

export function stellarPopulation(projects: number) {
  return Math.min(maximumStars, projects * starCountPerProject);
}

// Keep populous galaxies distinguishable after their particle counts reach
// the ceiling. At twenty projects the reference material has unit exposure.
export const galaxyLuminosity = (projects: number) => Math.log2(1 + projects * starCountPerProject / maximumStars);
