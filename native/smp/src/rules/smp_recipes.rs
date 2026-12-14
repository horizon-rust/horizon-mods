// Whether the market's prices let anyone get rich by crafting: buying items,
// crafting or smelting them into others, and selling those for more than
// they cost. The cheapest way to get each item from the market is found over
// the recipes (Bellman-Ford: a recipe lowers its result's cost to what its
// inputs cost, until nothing changes); an item the market buys for more than
// that cost is a loop. Fuel is left out, so a loop is found even where the
// fuel would eat the profit. At runtime the server loads every active recipe
// (vanilla, content mods and data packs) from the Horizon mod host via
// `recipes_glue::load` and appends the container-emptying mechanics below.
// No game types. Added to the game as `game::smp_recipes`; also a module of
// this crate, for its tests.

use super::smp_market::Price;
use std::collections::BTreeMap;

/// A recipe: `count` of `result` from the ingredients, each a choice of
/// items (any one of them) and how many of it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Recipe {
    pub result: String,
    pub count: u32,
    pub inputs: Vec<(Vec<String>, u32)>,
}

/// An item the market buys for more than it costs to make from what the
/// market sells.
#[derive(Clone, Debug, PartialEq)]
pub struct Loop {
    pub item: String,
    /// What the market pays for one.
    pub sell: i64,
    /// The least one costs, bought or crafted.
    pub cost: f64,
}

/// Items used up in crafting that leave another item behind (their
/// `craft_remainder`): a cake eats three milk buckets and hands back three
/// empty buckets. Costing such an ingredient at its full price would miss
/// that the leftovers are themselves sellable.
const REMAINDERS: &[(&str, &str)] = &[
    ("minecraft:milk_bucket", "minecraft:bucket"),
    ("minecraft:water_bucket", "minecraft:bucket"),
    ("minecraft:lava_bucket", "minecraft:bucket"),
    ("minecraft:honey_bottle", "minecraft:glass_bottle"),
    ("minecraft:dragon_breath", "minecraft:glass_bottle"),
];

/// Conversions no crafting recipe describes: using an item empties it
/// (a milk bucket drinks to an empty bucket, a stew eats to a bowl).
/// The market's guards must see these or the empties are free money
/// whenever the filled form is priced under the empty one.
const EMPTYING: &[(&str, &str)] = &[
    ("minecraft:milk_bucket", "minecraft:bucket"),
    ("minecraft:water_bucket", "minecraft:bucket"),
    ("minecraft:lava_bucket", "minecraft:bucket"),
    ("minecraft:powder_snow_bucket", "minecraft:bucket"),
    ("minecraft:cod_bucket", "minecraft:bucket"),
    ("minecraft:salmon_bucket", "minecraft:bucket"),
    ("minecraft:tropical_fish_bucket", "minecraft:bucket"),
    ("minecraft:pufferfish_bucket", "minecraft:bucket"),
    ("minecraft:tadpole_bucket", "minecraft:bucket"),
    ("minecraft:axolotl_bucket", "minecraft:bucket"),
    ("minecraft:sulfur_cube_bucket", "minecraft:bucket"),
    ("minecraft:honey_bottle", "minecraft:glass_bottle"),
    ("minecraft:dragon_breath", "minecraft:glass_bottle"),
    ("minecraft:potion", "minecraft:glass_bottle"),
    ("minecraft:mushroom_stew", "minecraft:bowl"),
    ("minecraft:rabbit_stew", "minecraft:bowl"),
    ("minecraft:beetroot_soup", "minecraft:bowl"),
    ("minecraft:suspicious_stew", "minecraft:bowl"),
];

/// Container-emptying conversions no crafting grid describes (filled buckets
/// to empty buckets, bottles to glass bottles, stews to bowls).
pub fn emptying() -> Vec<Recipe> {
    EMPTYING
        .iter()
        .map(|(from, to)| Recipe {
            result: (*to).to_owned(),
            count: 1,
            inputs: vec![(vec![(*from).to_owned()], 1)],
        })
        .collect()
}

/// Normalizes a recipe's ingredient list: sorts and deduplicates each slot's
/// candidate items, merges identical candidate sets (summing their counts so
/// a 3x3 single-material craft collapses to one input group), and rejects
/// recipes with any empty choice set.
pub fn normalize_inputs(raw: Vec<(Vec<String>, u32)>) -> Option<Vec<(Vec<String>, u32)>> {
    let mut merged: BTreeMap<Vec<String>, u32> = BTreeMap::new();
    for (mut choices, n) in raw {
        if n == 0 {
            continue;
        }
        choices.retain(|c| !c.is_empty() && c != "minecraft:air");
        choices.sort();
        choices.dedup();
        if choices.is_empty() {
            return None;
        }
        let total = merged.entry(choices).or_default();
        *total = total.saturating_add(n);
    }
    (!merged.is_empty()).then(|| merged.into_iter().collect())
}

/// Appends [`emptying`] conversions to runtime recipes and deduplicates
/// identical rows (such as smelting/blasting/smoking/campfire copies of the
/// same conversion) in a deterministic order.
pub fn finalize(mut recipes: Vec<Recipe>) -> Vec<Recipe> {
    recipes.extend(emptying());
    recipes.sort();
    recipes.dedup();
    recipes
}

/// What using `item` in a recipe leaves behind, if anything.
fn remainder_of(item: &str) -> Option<&'static str> {
    REMAINDERS
        .iter()
        .find(|(from, _)| *from == item)
        .map(|(_, to)| *to)
}

/// The least each item costs from the market: bought, or crafted from what
/// the market sells (absent: no way at all).
pub fn costs(prices: &BTreeMap<String, Price>, recipes: &[Recipe]) -> BTreeMap<String, f64> {
    let mut cost: BTreeMap<String, f64> = prices
        .iter()
        .filter(|(_, p)| p.buy > 0)
        .map(|(id, p)| (id.clone(), p.buy as f64))
        .collect();
    // Each round can only lower a cost; as many rounds as recipes is
    // Bellman-Ford's bound, and the loop stops as soon as nothing changes.
    for _ in 0..=recipes.len() {
        let mut changed = false;
        for r in recipes {
            if r.count == 0 {
                continue;
            }
            let mut total = 0.0;
            let mut makeable = true;
            for (choices, n) in &r.inputs {
                // An ingredient that leaves something behind (a milk
                // bucket returns its empty bucket) costs only what it
                // costs minus what the leftover sells for: a cake made
                // of three 11-coin milk buckets whose buckets resell for
                // 27 each is not a 42-coin cake. The emptying rows
                // themselves are excepted: there the leftover is the
                // result, and netting it would charge it twice.
                let best = choices
                    .iter()
                    .filter_map(|c| {
                        let have = cost.get(c)?;
                        let back = remainder_of(c)
                            .filter(|left| *left != r.result)
                            .and_then(|left| prices.get(left))
                            .filter(|p| p.sell > 0)
                            .map_or(0.0, |p| p.sell as f64);
                        Some(have - back)
                    })
                    .fold(f64::INFINITY, f64::min);
                if !best.is_finite() {
                    makeable = false;
                    break;
                }
                total += best * f64::from(*n);
            }
            if !makeable {
                continue;
            }
            let each = total / f64::from(r.count);
            let old = cost.get(&r.result).copied().unwrap_or(f64::INFINITY);
            if each < old - 1e-9 {
                cost.insert(r.result.clone(), each);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    cost
}

/// The items the market buys for more than they cost to get from it.
pub fn loops(prices: &BTreeMap<String, Price>, recipes: &[Recipe]) -> Vec<Loop> {
    let cost = costs(prices, recipes);
    prices
        .iter()
        .filter(|(_, p)| p.sell > 0)
        .filter_map(|(id, p)| {
            let c = *cost.get(id)?;
            (p.sell as f64 > c + 1e-9).then(|| Loop {
                item: id.clone(),
                sell: p.sell,
                cost: c,
            })
        })
        .collect()
}

#[cfg(test)]
/// An ingredient of a recipe file: an item, a `#tag`, or a list of either,
/// as the items it allows (`tags` maps a tag to its items, tags in tags
/// resolved).
fn choices(v: &serde_json::Value, tags: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    match v {
        serde_json::Value::String(s) => match s.strip_prefix('#') {
            Some(tag) => tags.get(tag).cloned().unwrap_or_default(),
            None => vec![s.clone()],
        },
        serde_json::Value::Array(a) => a.iter().flat_map(|x| choices(x, tags)).collect(),
        serde_json::Value::Object(o) => o
            .get("item")
            .or_else(|| o.get("tag"))
            .map(|x| choices(x, tags))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
/// A recipe JSON file (`data/minecraft/recipe/*.json`) as a recipe, for the
/// optional local-data test (`SMP_VANILLA_DATA`).
pub fn parse(json: &serde_json::Value, tags: &BTreeMap<String, Vec<String>>) -> Option<Recipe> {
    let kind = json.get("type")?.as_str()?;
    let result = json.get("result")?;
    let (result, count) = match result {
        serde_json::Value::String(s) => (s.clone(), 1),
        r => (
            r.get("id")?.as_str()?.to_owned(),
            r.get("count").and_then(|c| c.as_u64()).unwrap_or(1) as u32,
        ),
    };
    let one = |key: &str| json.get(key).map(|v| (choices(v, tags), 1));
    let raw: Vec<(Vec<String>, u32)> = match kind.strip_prefix("minecraft:")? {
        "crafting_shaped" => {
            let key = json.get("key")?.as_object()?;
            let mut counts: BTreeMap<char, u32> = BTreeMap::new();
            for row in json.get("pattern")?.as_array()? {
                for c in row.as_str()?.chars().filter(|c| *c != ' ') {
                    *counts.entry(c).or_default() += 1;
                }
            }
            counts
                .into_iter()
                .map(|(c, n)| Some((choices(key.get(&c.to_string())?, tags), n)))
                .collect::<Option<_>>()?
        }
        "crafting_shapeless" => json
            .get("ingredients")?
            .as_array()?
            .iter()
            .map(|i| (choices(i, tags), 1))
            .collect(),
        "crafting_transmute" => vec![one("input")?, one("material")?],
        "crafting_dye" => vec![one("target")?, one("dye")?],
        "crafting_decorated_pot" => vec![one("back")?, one("left")?, one("right")?, one("front")?],
        "crafting_imbue" => vec![(choices(json.get("material")?, tags), 8), one("source")?],
        "crafting_special_firework_rocket" => vec![one("shell")?, one("fuel")?],
        "smelting" | "blasting" | "smoking" | "campfire_cooking" | "stonecutting" => {
            vec![one("ingredient")?]
        }
        "smithing_transform" => vec![one("template")?, one("base")?, one("addition")?],
        _ => return None,
    };
    let inputs = normalize_inputs(raw)?;
    Some(Recipe {
        result,
        count,
        inputs,
    })
}

#[cfg(test)]
/// Item tags (`data/minecraft/tags/item/*.json`, by name: `logs`) resolved
/// into items, as `minecraft:logs` → items.
pub fn resolve_tags(raw: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
    fn expand(name: &str, raw: &BTreeMap<String, Vec<String>>, depth: u32, out: &mut Vec<String>) {
        let Some(values) = raw.get(name) else {
            return;
        };
        for v in values {
            match v.strip_prefix('#') {
                Some(t) if depth < 16 => expand(t, raw, depth + 1, out),
                Some(_) => {}
                None => out.push(v.clone()),
            }
        }
    }
    raw.keys()
        .map(|name| {
            let mut out = Vec::new();
            expand(name, raw, 0, &mut out);
            (name.clone(), out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::smp_market::{Config, Market};
    use super::*;
    use std::path::PathBuf;

    fn prices(list: &[(&str, i64, i64)]) -> BTreeMap<String, Price> {
        list.iter()
            .map(|(id, buy, sell)| {
                (
                    format!("minecraft:{id}"),
                    Price {
                        buy: *buy,
                        sell: *sell,
                    },
                )
            })
            .collect()
    }

    fn recipe(result: &str, count: u32, inputs: &[(&[&str], u32)]) -> Recipe {
        Recipe {
            result: format!("minecraft:{result}"),
            count,
            inputs: normalize_inputs(
                inputs
                    .iter()
                    .map(|(choices, n)| {
                        (
                            choices.iter().map(|c| format!("minecraft:{c}")).collect(),
                            *n,
                        )
                    })
                    .collect(),
            )
            .unwrap(),
        }
    }

    /// Small synthetic recipe fixture covering compression, single-material
    /// crafts, multi-ingredient crafts, container remainders, and unpriced
    /// intermediates (no game-data table).
    fn sample_recipes() -> Vec<Recipe> {
        finalize(vec![
            recipe("iron_block", 1, &[(&["iron_ingot"], 9)]),
            recipe("iron_ingot", 9, &[(&["iron_block"], 1)]),
            recipe("gold_block", 1, &[(&["gold_ingot"], 9)]),
            recipe("gold_ingot", 9, &[(&["gold_block"], 1)]),
            recipe("minecart", 1, &[(&["iron_ingot"], 5)]),
            recipe("cauldron", 1, &[(&["iron_ingot"], 7)]),
            recipe("bucket", 1, &[(&["iron_ingot"], 3)]),
            recipe("copper_trapdoor", 2, &[(&["copper_ingot"], 6)]),
            recipe("diamond_pickaxe", 1, &[(&["diamond"], 3), (&["stick"], 2)]),
            recipe("bread", 1, &[(&["wheat"], 3)]),
            recipe("cookie", 8, &[(&["wheat"], 2), (&["cocoa_beans"], 1)]),
            recipe(
                "cake",
                1,
                &[
                    (&["milk_bucket"], 3),
                    (&["sugar"], 2),
                    (&["egg"], 1),
                    (&["wheat"], 3),
                ],
            ),
            recipe("oak_planks", 4, &[(&["oak_log"], 1)]),
            recipe("stick", 4, &[(&["oak_planks"], 2)]),
            recipe("dried_kelp", 9, &[(&["dried_kelp_block"], 1)]),
            recipe("dried_kelp_block", 1, &[(&["dried_kelp"], 9)]),
            recipe("bricks", 1, &[(&["brick"], 4)]),
            recipe("brick_slab", 6, &[(&["bricks"], 3)]),
        ])
    }

    #[test]
    fn a_block_sold_dearer_than_its_ingots_is_a_loop() {
        let graph = sample_recipes();
        // 9 ingots at 30 make a block the market would buy for 300.
        let p = prices(&[("iron_ingot", 30, 8), ("iron_block", 0, 300)]);
        let found = loops(&p, &graph);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].item, "minecraft:iron_block");
        assert!((found[0].cost - 270.0).abs() < 1e-9);
        // The other way: a cheap block uncrafted into ingots the market buys.
        let p = prices(&[("iron_ingot", 30, 8), ("iron_block", 60, 0)]);
        let found = loops(&p, &graph);
        assert_eq!(found[0].item, "minecraft:iron_ingot", "{found:?}");
    }

    #[test]
    fn bread_from_cheap_wheat_and_planks_from_cheap_logs_are_loops() {
        let graph = sample_recipes();
        let p = prices(&[("wheat", 1, 0), ("bread", 5, 4)]);
        assert_eq!(loops(&p, &graph)[0].item, "minecraft:bread");
        let p = prices(&[("oak_log", 4, 1), ("oak_planks", 0, 2)]);
        assert_eq!(loops(&p, &graph)[0].item, "minecraft:oak_planks");
        // Through two recipes: logs → planks → sticks.
        let p = prices(&[("oak_log", 4, 1), ("stick", 0, 1)]);
        assert_eq!(loops(&p, &graph)[0].item, "minecraft:stick");
    }

    #[test]
    fn the_default_prices_have_no_loop() {
        let graph = sample_recipes();
        let config = Config::default();
        assert_eq!(loops(&config.items, &graph), []);
        // One price an item (spread 0), or one side closed.
        for (id, p) in &config.items {
            assert!(
                p.buy == 0 || p.sell == 0 || p.sell == p.buy,
                "{id} sells for {} and buys for {}",
                p.sell,
                p.buy
            );
        }
    }

    #[test]
    fn the_live_loops_are_found_and_closed() {
        let graph = sample_recipes();
        // Prices under which players buy ingredients, craft, and sell the
        // result for more: five iron ingots (45) into a minecart bought for
        // 75, and its kin.
        let p = prices(&[
            ("iron_ingot", 9, 9),
            ("minecart", 75, 75),
            ("cauldron", 105, 105),
            ("bucket", 45, 45),
            ("wheat", 1, 1),
            ("cocoa_beans", 4, 4),
            ("cookie", 2, 2),
            ("milk_bucket", 11, 11),
            ("sugar", 2, 2),
            ("egg", 2, 2),
            ("cake", 94, 94),
            ("dried_kelp_block", 18, 18),
            ("dried_kelp", 4, 4),
        ]);
        let all = loops(&p, &graph);
        let found: Vec<&str> = all.iter().map(|l| l.item.as_str()).collect();
        for item in [
            "minecraft:minecart",
            "minecraft:cauldron",
            "minecraft:bucket",
            "minecraft:cookie",
            "minecraft:cake",
            "minecraft:dried_kelp",
        ] {
            assert!(found.contains(&item), "{item} not flagged: {found:?}");
        }
        // `validate` closes their sell sides: the market refuses to buy
        // them until their prices are fixed (cake's buckets alone made
        // the cycle pay, but with cake and bucket both closed it cannot).
        let mut config = Config {
            items: p,
            ..Config::default()
        };
        super::super::smp_market::validate(&mut config, &graph);
        for item in [
            "minecraft:minecart",
            "minecraft:cauldron",
            "minecraft:bucket",
            "minecraft:cookie",
            "minecraft:cake",
            "minecraft:dried_kelp",
        ] {
            assert_eq!(
                config.items.get(item).map_or(0, |price| price.sell),
                0,
                "{item} still sellable"
            );
        }
    }

    #[test]
    fn a_recipe_that_hands_back_its_container_is_not_free_money() {
        let graph = sample_recipes();
        // Bucket at exactly its 3-ingot cost (27), milk_bucket cheap (11),
        // cake at exactly its ingredient sum (42): no plain recipe loop —
        // but drinking the milk sells the empty bucket for 27, and a cake
        // hands back three buckets, so both sell sides must close.
        let mut config = Config {
            items: prices(&[
                ("iron_ingot", 9, 9),
                ("bucket", 27, 27),
                ("milk_bucket", 11, 11),
                ("sugar", 2, 2),
                ("egg", 2, 2),
                ("wheat", 1, 1),
                ("cake", 42, 42),
            ]),
            ..Config::default()
        };
        super::super::smp_market::validate(&mut config, &graph);
        for item in ["minecraft:bucket", "minecraft:cake"] {
            assert_eq!(
                config.items.get(item).map_or(0, |price| price.sell),
                0,
                "{item} still sellable"
            );
        }
    }

    #[test]
    fn emptying_a_container_does_not_charge_its_leftover_twice() {
        let graph = sample_recipes();
        // Bucket at exactly its iron cost (27) with milk dearer (30):
        // emptying a milk bucket costs 30, not 30 minus the 27 the
        // bucket itself resells for, so the bucket stays sellable
        // (likewise glass_bottle under honey_bottle).
        let mut config = Config {
            items: prices(&[
                ("iron_ingot", 9, 9),
                ("bucket", 27, 27),
                ("milk_bucket", 30, 30),
                ("glass_bottle", 3, 3),
                ("honey_bottle", 5, 5),
            ]),
            ..Config::default()
        };
        super::super::smp_market::validate(&mut config, &graph);
        for (item, sell) in [
            ("minecraft:bucket", 27),
            ("minecraft:milk_bucket", 30),
            ("minecraft:glass_bottle", 3),
            ("minecraft:honey_bottle", 5),
        ] {
            assert_eq!(
                config.items.get(item).map_or(0, |price| price.sell),
                sell,
                "{item} wrongly closed"
            );
        }
    }

    #[test]
    fn validate_leaves_no_loop_in_a_fuzzed_price_list() {
        // Every item any synthetic recipe mentions, at pseudo-random
        // prices (some sides closed): after `validate`, no sell side may
        // exceed the cheapest crafted cost, whatever list a server runs.
        let mut seed = 0x5eed_u64;
        let mut rand = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed >> 33
        };
        let graph = sample_recipes();
        let mut ids = std::collections::BTreeSet::new();
        for r in &graph {
            ids.insert(r.result.clone());
            for (choices, _) in &r.inputs {
                ids.extend(choices.iter().cloned());
            }
        }
        let mut config = Config {
            items: ids
                .into_iter()
                .map(|id| {
                    (
                        id,
                        Price {
                            buy: (rand() % 40) as i64,
                            sell: (rand() % 40) as i64,
                        },
                    )
                })
                .collect(),
            ..Config::default()
        };
        let closed = super::super::smp_market::validate(&mut config, &graph);
        assert!(
            closed.iter().any(|l| l.contains("won't buy it")),
            "the fuzzed list closed nothing; the test would pass vacuously"
        );
        assert_eq!(
            loops(&config.items, &graph),
            [],
            "validate left a crafting loop open"
        );
    }

    #[test]
    fn single_ingredient_conversions_share_a_factor_but_pickaxes_do_not() {
        let graph = sample_recipes();
        // A minecart and a copper trapdoor are each made of one kind of
        // ingredient, so their factors move with that ingredient's: a
        // dumped copper ingot cannot be crafted into a full-price
        // trapdoor. A pickaxe (ingots and sticks) does not link them.
        let p = prices(&[
            ("copper_ingot", 3, 3),
            ("copper_trapdoor", 12, 12),
            ("iron_ingot", 9, 9),
            ("minecart", 75, 75),
            ("diamond", 200, 200),
            ("diamond_pickaxe", 300, 300),
        ]);
        let groups = super::super::smp_market::families(&p, &graph);
        let kin = |a: &str, b: &str| {
            groups
                .iter()
                .any(|g| g.iter().any(|x| x == a) && g.iter().any(|x| x == b))
        };
        assert!(
            kin("minecraft:copper_ingot", "minecraft:copper_trapdoor"),
            "{groups:?}"
        );
        assert!(
            kin("minecraft:iron_ingot", "minecraft:minecart"),
            "{groups:?}"
        );
        assert!(
            !kin("minecraft:iron_ingot", "minecraft:diamond"),
            "{groups:?}"
        );
        assert!(
            !kin("minecraft:diamond", "minecraft:diamond_pickaxe"),
            "{groups:?}"
        );
    }

    #[test]
    fn priced_items_linked_through_unpriced_intermediate_share_a_factor() {
        let graph = sample_recipes();
        // `brick` (2) and `brick_slab` (4) are priced, while `bricks` is NOT
        // in the price list. Single-input connectivity must still union through
        // `bricks` and return only the priced members.
        let p = prices(&[("brick", 2, 2), ("brick_slab", 4, 4), ("diamond", 200, 200)]);
        let groups = super::super::smp_market::families(&p, &graph);
        assert_eq!(
            groups,
            vec![vec![
                "minecraft:brick".to_owned(),
                "minecraft:brick_slab".to_owned()
            ]],
            "{groups:?}"
        );
    }

    #[test]
    fn apply_recipes_on_reload_closes_new_loops_and_links_families() {
        let mut config = Config {
            items: prices(&[
                ("brick", 2, 2),
                ("brick_slab", 4, 4),
                ("iron_ingot", 9, 9),
                ("minecart", 75, 75),
            ]),
            ..Config::default()
        };
        // Opened before a datapack adds a recipe.
        super::super::smp_market::validate(&mut config, &[]);
        let mut market = Market::new(config, &[]);
        market.book.items.insert(
            "minecraft:brick".into(),
            super::super::smp_market_prices::Track {
                factor: 0.4,
                ..Default::default()
            },
        );
        assert_eq!(market.book.factor("minecraft:brick_slab"), 1.0);

        // Reload introduces the recipes: minecart's sell side closes and
        // brick_slab links to brick at the lower factor (never raising brick).
        let graph = sample_recipes();
        let problems = market.apply_recipes(&graph);
        assert!(
            problems
                .iter()
                .any(|l| l.contains("minecraft:minecart") && l.contains("won't buy it")),
            "{problems:?}"
        );
        assert_eq!(market.config.items["minecraft:minecart"].sell, 0);
        assert_eq!(market.book.factor("minecraft:brick"), 0.4);
        assert_eq!(market.book.factor("minecraft:brick_slab"), 0.4);
    }

    #[test]
    fn recipe_files_read_as_recipes() {
        let tags = resolve_tags(
            &[
                (
                    "minecraft:planks",
                    vec!["minecraft:oak_planks", "#minecraft:x"],
                ),
                ("minecraft:x", vec![]),
                (
                    "minecraft:oak_logs",
                    vec!["minecraft:oak_log", "minecraft:oak_wood"],
                ),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.into_iter().map(str::to_owned).collect()))
            .collect(),
        );
        let shaped: serde_json::Value = serde_json::from_str(
            r##"{"type":"minecraft:crafting_shaped","key":{"#":"minecraft:iron_ingot","S":"#minecraft:planks"},
            "pattern":["# #","#S#"," # "],"result":{"id":"minecraft:bucket"}}"##,
        )
        .unwrap();
        let r = parse(&shaped, &tags).unwrap();
        assert_eq!(r.result, "minecraft:bucket");
        assert_eq!(
            r.inputs,
            [
                (vec!["minecraft:iron_ingot".to_owned()], 5),
                (vec!["minecraft:oak_planks".to_owned()], 1)
            ]
        );
        let shapeless: serde_json::Value = serde_json::from_str(
            r##"{"type":"minecraft:crafting_shapeless","ingredients":["#minecraft:oak_logs"],"result":{"count":4,"id":"minecraft:oak_planks"}}"##,
        )
        .unwrap();
        let r = parse(&shapeless, &tags).unwrap();
        assert_eq!((r.count, r.inputs[0].0.len()), (4, 2));
        let smelt: serde_json::Value = serde_json::from_str(
            r#"{"type":"minecraft:smelting","ingredient":["minecraft:a","minecraft:b"],"result":{"id":"minecraft:c"}}"#,
        )
        .unwrap();
        assert_eq!(parse(&smelt, &tags).unwrap().inputs[0].0.len(), 2);
        let special: serde_json::Value =
            serde_json::from_str(r#"{"type":"minecraft:crafting_special_repairitem"}"#).unwrap();
        assert_eq!(parse(&special, &tags), None);
    }

    /// The game's own recipe and tag files: `SMP_VANILLA_DATA` (a
    /// `data/minecraft` folder), or a Horizon checkout's prepared resources
    /// beside this repository. None when neither is there (CI).
    fn vanilla_data() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("SMP_VANILLA_DATA") {
            return Some(PathBuf::from(p));
        }
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let p = home.join("code/horizon/.local/horizon-client/26.3/data/minecraft");
        p.join("recipe").is_dir().then_some(p)
    }

    /// The worst drift: prices moved 0.2x..1.6x, an item sold at the top
    /// while what makes it is bought at the bottom, unless they share one
    /// price (a family), must not loop; and the checker must find the
    /// loops that are there.
    fn worst_drift_check(config: &Config, recipes: &[Recipe]) {
        let families = super::super::smp_market::families(&config.items, recipes);
        let (lo, hi) = (config.dynamic.min_factor, config.dynamic.max_factor);
        let worst = |items: &BTreeMap<String, Price>, families: &[Vec<String>]| {
            let mut worst = Vec::new();
            for (id, p) in items.iter().filter(|(_, p)| p.sell > 0) {
                let kin = |other: &String| {
                    other == id || families.iter().any(|f| f.contains(id) && f.contains(other))
                };
                let moved: BTreeMap<String, Price> = items
                    .iter()
                    .map(|(other, q)| {
                        let f = if kin(other) { hi } else { lo };
                        // In hundredths, so rounding hides nothing.
                        let scale = |v: i64| (v as f64 * f * 100.0).round() as i64;
                        (
                            other.clone(),
                            Price {
                                buy: scale(q.buy),
                                sell: scale(q.sell),
                            },
                        )
                    })
                    .collect();
                if let Some(c) = costs(&moved, recipes).get(id)
                    && p.sell as f64 * hi * 100.0 > c + 1e-6
                {
                    worst.push((id.clone(), p.sell as f64 * hi, *c / 100.0));
                }
            }
            worst
        };
        assert_eq!(
            worst(&config.items, &families),
            [],
            "loops once prices move"
        );
        // A gold block sold for its 9 ingots: no loop while they share one
        // price; one once the ingots drift down and the block up.
        let mut blocks = config.items.clone();
        blocks.insert("minecraft:gold_block".into(), Price { buy: 0, sell: 180 });
        assert_eq!(
            worst(
                &blocks,
                &super::super::smp_market::families(&blocks, recipes)
            ),
            []
        );
        assert_eq!(worst(&blocks, &[])[0].0, "minecraft:gold_block");
        // The checker does find a loop through the recipes.
        let mut cheap = config.items.clone();
        cheap.insert("minecraft:iron_block".into(), Price { buy: 0, sell: 300 });
        assert_eq!(loops(&cheap, recipes)[0].item, "minecraft:iron_block");
    }

    #[test]
    fn worst_drift_is_guarded_on_synthetic_and_optional_local_data() {
        // Always check the drift invariant on the synthetic fixture in CI.
        let synthetic = sample_recipes();
        let config = Config::default();
        assert_eq!(loops(&config.items, &synthetic), []);
        worst_drift_check(&config, &synthetic);

        // When the player's own recipe files are available locally, also check
        // the full file-walked graph.
        let Some(data) = vanilla_data() else {
            return;
        };
        let read = |p: &std::path::Path| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
        };
        // Tags in folders too: `tags/item/enchantable/sword.json` is
        // `minecraft:enchantable/sword`.
        fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "json") {
                    out.push(path);
                }
            }
        }
        let root = data.join("tags/item");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let mut raw = BTreeMap::new();
        for path in files {
            let name = path.strip_prefix(&root).unwrap().with_extension("");
            let values = read(&path)["values"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v.get("id")?.as_str())
                        .map(str::to_owned)
                })
                .collect();
            raw.insert(format!("minecraft:{}", name.to_string_lossy()), values);
        }
        let tags = resolve_tags(&raw);
        let mut recipes = Vec::new();
        for entry in std::fs::read_dir(data.join("recipe")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "json")
                && let Some(r) = parse(&read(&path), &tags)
            {
                recipes.push(r);
            }
        }
        let recipes = finalize(recipes);
        assert!(recipes.len() > 1000, "{} recipes", recipes.len());
        assert_eq!(loops(&config.items, &recipes), []);
        worst_drift_check(&config, &recipes);
    }
}
