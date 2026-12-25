//! La programmation cote preparation : horloges, sequences, grille, regles et campagnes. Un module par fichier de tests du C#, sous les memes noms.

#![recursion_limit = "512"]

mod campaign_editor;
mod clock_condition_editor;
mod clock_editor;
mod clock_planner;
mod golden_clocks;
mod grid_editor;
mod grid_page;
#[path = "../post/harness.rs"]
mod harness;
mod post_campaigns;
mod post_clocks;
mod post_conditions;
mod post_grid;
mod post_lifetime;
mod post_sequence_delete;
mod post_sequences;
mod rig;
mod rules_editor;
mod sequence_delete;
mod sequence_editor;
mod support;
