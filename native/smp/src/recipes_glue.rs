//! Loads the server's active recipes from the Horizon mod host at runtime,
//! converting vanilla, data-pack and mod recipes into [`smp_recipes::Recipe`]
//! for the market's anti-arbitrage guards.

use crate::smp_market::item_id;
use crate::smp_recipes::{self, Recipe};
use mod_api::item::crafting::Shape;
use mod_api::{Host, Ingredient, RecipeRule};

/// Reads every recipe currently in force on `host` (vanilla, content mods and
/// the world's data packs), converts the item-to-item recipes into
/// [`smp_recipes::Recipe`], deduplicates them and appends the container-emptying
/// rules.
///
/// Returns `(recipes, host_recipe_count)`, where `host_recipe_count` is the
/// number of raw recipes converted from `host` before appending container
/// emptying rules.
pub(crate) fn load(host: &dyn Host) -> (Vec<Recipe>, usize) {
    let mut out = Vec::new();
    for kind in host.recipe_types().iter() {
        for recipe in host.recipes_of_type(kind).iter() {
            convert(host, recipe, &mut out);
        }
    }
    let host_count = out.len();
    (smp_recipes::finalize(out), host_count)
}

fn choices(ing: &Ingredient) -> Option<Vec<String>> {
    // Simple ingredients and Difference/Intersection shapes keep their filtered
    // candidate list in `order`; non-simple predicates may leave `order` empty
    // while retaining their candidate superset in `items`. When a Difference or
    // Intersection filters `order` down to empty, do not fall back to the
    // unfiltered `items` superset.
    let mut list: Vec<String> = if !ing.order.is_empty() {
        ing.order
            .iter()
            .map(|s| item_id(s))
            .filter(|s| !s.is_empty() && s != "minecraft:air")
            .collect()
    } else if matches!(
        ing.children,
        Some((Shape::Difference | Shape::Intersection, _))
    ) {
        return None;
    } else {
        ing.items
            .iter()
            .map(|s| item_id(s))
            .filter(|s| !s.is_empty() && s != "minecraft:air")
            .collect()
    };
    list.sort();
    list.dedup();
    (!list.is_empty()).then_some(list)
}

fn push_recipe(
    out: &mut Vec<Recipe>,
    result: &str,
    count: u32,
    raw_inputs: Vec<(Option<Vec<String>>, u32)>,
) {
    if count == 0 {
        return;
    }
    let result = item_id(result);
    if result.is_empty() || result == "minecraft:air" {
        return;
    }
    let Some(inputs): Option<Vec<(Vec<String>, u32)>> =
        raw_inputs.into_iter().map(|(c, n)| Some((c?, n))).collect()
    else {
        return;
    };
    if let Some(inputs) = smp_recipes::normalize_inputs(inputs) {
        out.push(Recipe {
            result,
            count,
            inputs,
        });
    }
}

fn convert(host: &dyn Host, recipe: &mod_api::Recipe, out: &mut Vec<Recipe>) {
    if let Some(rule) = &recipe.rule {
        match rule {
            RecipeRule::Stonecutting { input, result } => {
                push_recipe(
                    out,
                    &result.item().id(host),
                    result.count(),
                    vec![(choices(input), 1)],
                );
            }
            RecipeRule::SmithingTransform {
                template,
                base,
                addition,
                result,
            } => {
                if let Some(rid) = result.item.as_deref() {
                    let mut raw = Vec::with_capacity(3);
                    if let Some(t) = template {
                        raw.push((choices(t), 1));
                    }
                    raw.push((choices(base), 1));
                    if let Some(a) = addition {
                        raw.push((choices(a), 1));
                    }
                    push_recipe(out, rid, result.count, raw);
                }
            }
            RecipeRule::Transmute {
                input,
                material,
                min,
                max,
                add_count,
                result,
            } => {
                if let Some(rid) = result.item.as_deref() {
                    let lo = (*min).max(1) as u32;
                    let hi = (*max).max(*min).max(1) as u32;
                    let emit = |out: &mut Vec<Recipe>, m: u32| {
                        let count = if *add_count {
                            result.count.saturating_add(m)
                        } else {
                            result.count
                        };
                        push_recipe(
                            out,
                            rid,
                            count,
                            vec![(choices(input), 1), (choices(material), m)],
                        );
                    };
                    emit(out, lo);
                    // `(cost(input) + k * cost(material)) / (base + k)` is
                    // monotonic in `k`, so checking both endpoints covers the
                    // cheapest possible per-item cost.
                    if *add_count && hi > lo {
                        emit(out, hi);
                    }
                }
            }
            RecipeRule::Dye {
                target,
                dye,
                result,
            } => {
                if let Some(rid) = result.item.as_deref() {
                    push_recipe(
                        out,
                        rid,
                        result.count,
                        vec![(choices(target), 1), (choices(dye), 1)],
                    );
                }
            }
            RecipeRule::DecoratedPot {
                back,
                left,
                right,
                front,
                result,
            } => {
                if let Some(rid) = result.item.as_deref() {
                    push_recipe(
                        out,
                        rid,
                        result.count,
                        vec![
                            (choices(back), 1),
                            (choices(left), 1),
                            (choices(right), 1),
                            (choices(front), 1),
                        ],
                    );
                }
            }
            RecipeRule::Imbue {
                source,
                material,
                result,
            } => {
                if let Some(rid) = result.item.as_deref() {
                    push_recipe(
                        out,
                        rid,
                        result.count,
                        vec![(choices(material), 8), (choices(source), 1)],
                    );
                }
            }
            RecipeRule::FireworkRocket {
                shell,
                fuel,
                result,
                ..
            } => {
                // The firework star is optional; the cheapest rocket is shell + fuel.
                if let Some(rid) = result.item.as_deref() {
                    push_recipe(
                        out,
                        rid,
                        result.count,
                        vec![(choices(shell), 1), (choices(fuel), 1)],
                    );
                }
            }
            // Decorated, cloned, damaged or same-item rules (smithing trim,
            // banner duplicate, shield decoration, book cloning, firework
            // stars, map extending, item repair): outputs are not plain items
            // the market trades.
            _ => {}
        }
        return;
    }

    if let Some(result) = recipe.results.first()
        && !recipe.ingredients.is_empty()
    {
        let raw = recipe.ingredients.iter().map(|i| (choices(i), 1)).collect();
        push_recipe(out, &result.item().id(host), result.count(), raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::prelude::ItemsHost;
    use mod_api::testing::FakeHost;
    use mod_api::{BackendRef, Identifier, ItemStack, RecipeTemplate};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    struct TestRecipeHost {
        inner: FakeHost,
        by_type: BTreeMap<String, Arc<[mod_api::Recipe]>>,
    }

    impl mod_api::prelude::RecipesHost for TestRecipeHost {
        fn recipe_types(&self) -> Arc<[String]> {
            self.by_type.keys().cloned().collect::<Vec<_>>().into()
        }

        fn recipes_of_type(&self, kind: &str) -> Arc<[mod_api::Recipe]> {
            self.by_type
                .get(kind)
                .cloned()
                .unwrap_or_else(|| Arc::from([]))
        }
    }

    impl Host for TestRecipeHost {
        fn backend(&self) -> Option<BackendRef<'_>> {
            self.inner.backend()
        }
    }

    mod_api::impl_host_areas!(TestRecipeHost, except(recipes));

    fn stack(host: &FakeHost, id: &str, count: u32) -> ItemStack {
        let ident = Identifier::parse(id).unwrap();
        let key = host.item_key(&ident).unwrap();
        ItemStack::new(key, count).unwrap()
    }

    #[test]
    fn converts_typed_recipes_and_rules_from_host() {
        let mut inner = FakeHost::new();
        inner
            .registries
            .resolve_items(
                [
                    "minecraft:iron_block",
                    "minecraft:iron_ingot",
                    "minecraft:stone_slab",
                ]
                .into_iter()
                .map(|id| Identifier::parse(id).unwrap()),
            )
            .unwrap();

        // Shaped: 9 identical iron_ingot cells collapse to one input of count 9.
        let mut iron_block = mod_api::Recipe::new(
            "minecraft:iron_block",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        iron_block.ingredients = (0..9)
            .map(|_| Ingredient::of(vec!["minecraft:iron_ingot".into()]))
            .collect();
        iron_block.results = vec![stack(&inner, "minecraft:iron_block", 1)];

        // Duplicate cooking recipes (smelting + blasting) collapse to one row.
        let mut smelt = mod_api::Recipe::new(
            "minecraft:iron_from_smelting",
            "minecraft:smelting",
            Arc::new(serde_json::json!({})),
        );
        smelt.ingredients = vec![Ingredient::of(vec!["minecraft:raw_iron".into()])];
        smelt.results = vec![stack(&inner, "minecraft:iron_ingot", 1)];

        let mut blast = mod_api::Recipe::new(
            "minecraft:iron_from_blasting",
            "minecraft:blasting",
            Arc::new(serde_json::json!({})),
        );
        blast.ingredients = vec![Ingredient::of(vec!["minecraft:raw_iron".into()])];
        blast.results = vec![stack(&inner, "minecraft:iron_ingot", 1)];

        // Stonecutting rule.
        let mut cut = mod_api::Recipe::new(
            "minecraft:stone_slab_from_stone_stonecutting",
            "minecraft:stonecutting",
            Arc::new(serde_json::json!({})),
        );
        cut.rule = Some(RecipeRule::Stonecutting {
            input: Ingredient::of(vec!["minecraft:stone".into()]),
            result: stack(&inner, "minecraft:stone_slab", 2),
        });

        // SmithingTransform with optional template omitted.
        let mut smith = mod_api::Recipe::new(
            "test:upgrade",
            "minecraft:smithing",
            Arc::new(serde_json::json!({})),
        );
        smith.rule = Some(RecipeRule::SmithingTransform {
            template: None,
            base: Ingredient::of(vec!["minecraft:diamond_sword".into()]),
            addition: Some(Ingredient::of(vec!["minecraft:netherite_ingot".into()])),
            result: RecipeTemplate::new(Some("minecraft:netherite_sword".into()), 1, None),
        });

        // DecoratedPot: 4 identical sides collapse to one input of count 4.
        let mut pot = mod_api::Recipe::new(
            "minecraft:decorated_pot",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        let side = Ingredient::of(vec!["minecraft:brick".into()]);
        pot.rule = Some(RecipeRule::DecoratedPot {
            back: side.clone(),
            left: side.clone(),
            right: side.clone(),
            front: side,
            result: RecipeTemplate::new(Some("minecraft:decorated_pot".into()), 1, None),
        });

        // FireworkRocket: cheapest is 1 paper + 1 gunpowder -> 3 rockets.
        let mut rocket = mod_api::Recipe::new(
            "minecraft:firework_rocket",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        rocket.rule = Some(RecipeRule::FireworkRocket {
            shell: Ingredient::of(vec!["minecraft:paper".into()]),
            fuel: Ingredient::of(vec!["minecraft:gunpowder".into()]),
            star: Ingredient::of(vec!["minecraft:firework_star".into()]),
            result: RecipeTemplate::new(Some("minecraft:firework_rocket".into()), 3, None),
        });

        // Transmute with add_count emits both min and max endpoints.
        let mut transmute = mod_api::Recipe::new(
            "test:transmute",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        transmute.rule = Some(RecipeRule::Transmute {
            input: Ingredient::of(vec!["test:a".into()]),
            material: Ingredient::of(vec!["test:b".into()]),
            min: 1,
            max: 4,
            add_count: true,
            result: RecipeTemplate::new(Some("test:out".into()), 1, None),
        });

        // Dye rule.
        let mut dye = mod_api::Recipe::new(
            "test:dye",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        dye.rule = Some(RecipeRule::Dye {
            target: Ingredient::of(vec!["test:cloth".into()]),
            dye: Ingredient::of(vec!["minecraft:red_dye".into()]),
            result: RecipeTemplate::new(Some("test:red_cloth".into()), 1, None),
        });

        // Imbue rule: 8 material + 1 source.
        let mut imbue = mod_api::Recipe::new(
            "minecraft:tipped_arrow",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        imbue.rule = Some(RecipeRule::Imbue {
            source: Ingredient::of(vec!["minecraft:lingering_potion".into()]),
            material: Ingredient::of(vec!["minecraft:arrow".into()]),
            result: RecipeTemplate::new(Some("minecraft:tipped_arrow".into()), 8, None),
        });

        // Difference shape whose `order` filtered to empty must be skipped
        // rather than falling back to the unfiltered `items` superset.
        let mut empty_diff = mod_api::Recipe::new(
            "test:empty_diff",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        let mut excluded = Ingredient::of(vec!["minecraft:stone".into()]);
        excluded.order.clear();
        excluded.children = Some((
            Shape::Difference,
            vec![
                Ingredient::of(vec!["minecraft:stone".into()]),
                Ingredient::of(vec!["minecraft:stone".into()]),
            ],
        ));
        empty_diff.ingredients = vec![excluded];
        empty_diff.results = vec![stack(&inner, "minecraft:stone_slab", 2)];

        // Skipped rule: RepairItem.
        let mut repair = mod_api::Recipe::new(
            "minecraft:repair_item",
            "minecraft:crafting",
            Arc::new(serde_json::json!({})),
        );
        repair.rule = Some(RecipeRule::RepairItem);

        let mut by_type = BTreeMap::new();
        by_type.insert(
            "minecraft:crafting".to_owned(),
            Arc::from([
                iron_block, pot, rocket, transmute, dye, imbue, empty_diff, repair,
            ]),
        );
        by_type.insert("minecraft:smelting".to_owned(), Arc::from([smelt]));
        by_type.insert("minecraft:blasting".to_owned(), Arc::from([blast]));
        by_type.insert("minecraft:stonecutting".to_owned(), Arc::from([cut]));
        by_type.insert("minecraft:smithing".to_owned(), Arc::from([smith]));

        let host = TestRecipeHost { inner, by_type };
        let (recipes, host_count) = load(&host);
        // 11 raw converted recipes (transmute emits 2; empty_diff & repair skipped).
        assert_eq!(host_count, 11);

        assert!(recipes.contains(&Recipe {
            result: "minecraft:iron_block".into(),
            count: 1,
            inputs: vec![(vec!["minecraft:iron_ingot".into()], 9)],
        }));
        // Smelting + blasting merged to one unique conversion.
        assert_eq!(
            recipes
                .iter()
                .filter(|r| r.result == "minecraft:iron_ingot"
                    && r.inputs == vec![(vec!["minecraft:raw_iron".into()], 1)])
                .count(),
            1
        );
        assert!(recipes.contains(&Recipe {
            result: "minecraft:stone_slab".into(),
            count: 2,
            inputs: vec![(vec!["minecraft:stone".into()], 1)],
        }));
        assert!(recipes.contains(&Recipe {
            result: "minecraft:netherite_sword".into(),
            count: 1,
            inputs: vec![
                (vec!["minecraft:diamond_sword".into()], 1),
                (vec!["minecraft:netherite_ingot".into()], 1),
            ],
        }));
        assert!(recipes.contains(&Recipe {
            result: "minecraft:decorated_pot".into(),
            count: 1,
            inputs: vec![(vec!["minecraft:brick".into()], 4)],
        }));
        assert!(recipes.contains(&Recipe {
            result: "minecraft:firework_rocket".into(),
            count: 3,
            inputs: vec![
                (vec!["minecraft:gunpowder".into()], 1),
                (vec!["minecraft:paper".into()], 1),
            ],
        }));
        assert!(recipes.contains(&Recipe {
            result: "test:out".into(),
            count: 2,
            inputs: vec![(vec!["test:a".into()], 1), (vec!["test:b".into()], 1)],
        }));
        assert!(recipes.contains(&Recipe {
            result: "test:out".into(),
            count: 5,
            inputs: vec![(vec!["test:a".into()], 1), (vec!["test:b".into()], 4)],
        }));
        assert!(recipes.contains(&Recipe {
            result: "test:red_cloth".into(),
            count: 1,
            inputs: vec![
                (vec!["minecraft:red_dye".into()], 1),
                (vec!["test:cloth".into()], 1),
            ],
        }));
        assert!(recipes.contains(&Recipe {
            result: "minecraft:tipped_arrow".into(),
            count: 8,
            inputs: vec![
                (vec!["minecraft:arrow".into()], 8),
                (vec!["minecraft:lingering_potion".into()], 1),
            ],
        }));
        // Container-emptying conversions are appended.
        assert!(recipes.contains(&Recipe {
            result: "minecraft:bucket".into(),
            count: 1,
            inputs: vec![(vec!["minecraft:milk_bucket".into()], 1)],
        }));
    }
}
