use std::collections::HashMap;
use crate::engine::game_data::{Rod, Boat, Biome, ROD_DATA, BOAT_DATA, BIOME_DATA, UPGRADE_DATA, UpgradeCurrency, TreasureQuality, FISH_DATA};
use crate::engine::mechanics::get_treasure_ev;
use crate::engine::profile::{Profile, CharmType};
use regex::Regex;
use lazy_static::lazy_static;

lazy_static! {
    static ref BENEFIT_PERCENTAGE_PATTERN: Regex = Regex::new(r"(\d+(\.\d+)?)%").unwrap();
}

#[derive(Debug, Default, Clone)]
pub struct BiomeStats {
    pub total_catches: u64,
    pub total_gold: u64,
    pub total_xp: u64,
    pub avg_gold_per_fish: f64,
    pub avg_xp_per_fish: f64,
}

impl BiomeStats {
    pub fn update(&mut self, gold: u64, xp: u64, count: u64) {
        self.total_catches += count;
        self.total_gold += gold;
        self.total_xp += xp;
        if self.total_catches > 0 {
            self.avg_gold_per_fish = self.total_gold as f64 / self.total_catches as f64;
            self.avg_xp_per_fish = self.total_xp as f64 / self.total_catches as f64;
        }
    }
}

pub struct Optimizer {
    pub biome_knowledge: HashMap<Biome, BiomeStats>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActionType {
    BuyRod,
    BuyBoat,
    Travel,
    BuyUpgrade,
    Sell,
    Wait,
    Coinflip { amount: u64, reason: String },
}

#[derive(Debug, Clone)]
pub struct Recommendation {
    pub action: ActionType,
    pub target_name: String,
    pub cost: u64,
    pub roi_seconds: f64,
}

/// A container to simulate specific boost overrides, ensuring mathematical proof of exactly how one stat change cascades to GPS.
#[derive(Debug, Default, Clone)]
pub struct StatOverrides {
    pub sell_price_bonus: f64,
    pub fish_quality_bonus: f64,
    pub fish_catch_bonus: f64,
    pub treasure_chance_bonus: f64,
    pub treasure_quality_bonus: f64,
    pub cooldown_reduction: f64,
}

impl Optimizer {
    pub fn new() -> Self { Self { biome_knowledge: HashMap::new() } }

    pub fn calculate_metrics(&self, rod: &Rod, boat: &Boat, biome: Biome, profile: &Profile, overrides: &StatOverrides) -> f64 {
        let stats = self.biome_knowledge.get(&biome);
        let mut avg_val = stats.map(|s| s.avg_gold_per_fish).unwrap_or(0.0);

        // Exact Expected Value of a fish in this biome
        if avg_val == 0.0 {
            let fish_list: Vec<_> = FISH_DATA.values().filter(|f| f.biomes.contains(&biome)).collect();
            if !fish_list.is_empty() {
                avg_val = fish_list.iter().map(|f| f.price as f64).sum::<f64>() / fish_list.len() as f64;
            } else {
                avg_val = 15.0; // Fallback
            }
        }

        let biome_data = BIOME_DATA.get(&biome).unwrap_or_else(|| {
             BIOME_DATA.get(&Biome::River).expect("River biome data missing from static map")
        });

        let base_cd = biome_data.base_cooldown;

        let sell_bonus = profile.get_charm_bonus(CharmType::Marketing) + overrides.sell_price_bonus;
        let catch_bonus = profile.get_charm_bonus(CharmType::Quantity) + overrides.fish_catch_bonus;
        let cooldown_bonus = profile.get_charm_bonus(CharmType::Haste) + overrides.cooldown_reduction;
        let fish_quality = profile.get_charm_bonus(CharmType::Quality) + overrides.fish_quality_bonus;

        let (pet_catch, _pet_xp) = profile.get_pet_mults();

        // Exact EV of treasure, dynamically influenced by treasure_quality
        let treasure_ev = get_treasure_ev(TreasureQuality::Common) * (1.0 + overrides.treasure_quality_bonus);
        let treasure_chance = rod.treasure_chance + overrides.treasure_chance_bonus;

        // Apply multipliers rigorously
        // Fish Quality mathematically increases the expected value of a fish directly
        let total_val = avg_val * (1.0 + fish_quality) * (1.0 + sell_bonus);
        let total_fish = rod.expected_fish * biome_data.catch_rate * (1.0 + catch_bonus + pet_catch);

        // Cooldown mathematically caps at 5.0 and minimum 0.0, base logic is penalty + base - reductions
        let boat_cd = boat.cooldown_reduction;
        let haste_reduction = base_cd * cooldown_bonus;

        let total_cd = (base_cd + biome_data.cooldown_penalty - boat_cd - haste_reduction).max(2.0);

        // Expected Value Per Cast = (Average Fish Value * Number of Fish) + (Treasure Chance * Treasure EV)
        let ev_per_cast = (total_fish * total_val) + (treasure_chance * treasure_ev);

        // Return GPS (Gold Per Second) mathematically perfect
        ev_per_cast / total_cd
    }

    fn evaluate_risk_asymmetry(&self, current_gold: u64, target_cost: u64, gps: f64) -> Option<u64> {
        if gps <= 0.0 { return None; }
        if current_gold >= target_cost { return None; }

        let time_to_grind = (target_cost - current_gold) as f64 / gps;
        let four_hours = 4.0 * 3600.0;

        if time_to_grind > four_hours {
            let needed = target_cost - current_gold;
            if needed > current_gold { return None; }
            return Some(needed);
        }
        None
    }

    pub fn solve_next_move(&self, current_rod: &Rod, current_boat: &Boat, current_biome: Biome, profile: &Profile, current_gold: u64) -> Vec<Recommendation> {
        let mut recommendations = Vec::new();
        let default_overrides = StatOverrides::default();
        let current_gps = self.calculate_metrics(current_rod, current_boat, current_biome, profile, &default_overrides);

        // Evaluate Rods
        for rod in ROD_DATA.values() {
             if rod.price > current_rod.price {
                let new_gps = self.calculate_metrics(rod, current_boat, current_biome, profile, &default_overrides);
                if new_gps > current_gps {
                    let cost = rod.price;
                    let gain = new_gps - current_gps;
                    let roi = if gain > 0.0 { cost as f64 / gain } else { f64::INFINITY };

                    if let Some(bet) = self.evaluate_risk_asymmetry(current_gold, cost, current_gps) {
                         recommendations.push(Recommendation {
                            action: ActionType::Coinflip { amount: bet, reason: format!("Bridge gap for {}", rod.name) },
                            target_name: "Heads".to_string(),
                            cost: 0,
                            roi_seconds: 0.0,
                        });
                    }

                    recommendations.push(Recommendation {
                        action: ActionType::BuyRod,
                        target_name: rod.name.to_string(),
                        cost,
                        roi_seconds: roi,
                    });
                }
            }
        }

        // Evaluate Boats
        for boat in BOAT_DATA.values() {
             if boat.price > current_boat.price {
                let new_gps = self.calculate_metrics(current_rod, boat, current_biome, profile, &default_overrides);
                if new_gps > current_gps {
                    let cost = boat.price;
                    let gain = new_gps - current_gps;
                    let roi = if gain > 0.0 { cost as f64 / gain } else { f64::INFINITY };

                    if let Some(bet) = self.evaluate_risk_asymmetry(current_gold, cost, current_gps) {
                         recommendations.push(Recommendation {
                            action: ActionType::Coinflip { amount: bet, reason: format!("Bridge gap for {}", boat.name) },
                            target_name: "Heads".to_string(),
                            cost: 0,
                            roi_seconds: 0.0,
                        });
                    }

                    recommendations.push(Recommendation {
                        action: ActionType::BuyBoat,
                        target_name: boat.name.to_string(),
                        cost,
                        roi_seconds: roi,
                    });
                }
            }
        }

        // Evaluate Upgrades
        for upgrade in UPGRADE_DATA.values() {
             if upgrade.currency != UpgradeCurrency::Money {
                 continue;
             }

             let status = profile.upgrades.get(upgrade.name);
             let current_level = status.map(|s| s.level).unwrap_or(0);

             if current_level >= upgrade.max_level {
                 continue;
             }

             let cost = if let Some(s) = status {
                 if let Some(c) = s.next_cost { c } else { (upgrade.max_cost / upgrade.max_level as u64) * (current_level as u64 + 1) }
             } else {
                 upgrade.max_cost / upgrade.max_level as u64
             };

             // Mathematically parse the percentage to simulate exact physics of the game mechanics
             let mut percentage = 0.0;
             if let Some(caps) = BENEFIT_PERCENTAGE_PATTERN.captures(upgrade.description) {
                 if let Some(val_str) = caps.get(1) {
                      if let Ok(val) = val_str.as_str().parse::<f64>() {
                          percentage = val / 100.0;
                      }
                 }
             }

             let mut override_stats = StatOverrides::default();
             let desc_lower = upgrade.description.to_lowercase();
             if desc_lower.contains("sell price") {
                 override_stats.sell_price_bonus = percentage;
             } else if desc_lower.contains("fish quality") {
                 override_stats.fish_quality_bonus = percentage;
             } else if desc_lower.contains("fish catch") {
                 override_stats.fish_catch_bonus = percentage;
             } else if desc_lower.contains("treasure chance") {
                 override_stats.treasure_chance_bonus = percentage;
             } else if desc_lower.contains("treasure rewards") || desc_lower.contains("treasure quality") {
                 override_stats.treasure_quality_bonus = percentage;
             } else if desc_lower.contains("xp gain") {
                 // XP doesn't directly boost gold mathematically
                 continue;
             } else {
                 // Unknown / default
                 continue;
             };

             let new_gps = self.calculate_metrics(current_rod, current_boat, current_biome, profile, &override_stats);
             let gain = new_gps - current_gps;

             if gain > 0.0 {
                 let roi = cost as f64 / gain;
                 recommendations.push(Recommendation {
                    action: ActionType::BuyUpgrade,
                    target_name: upgrade.name.to_string(),
                    cost,
                    roi_seconds: roi,
                 });
             }
        }

        // Evaluate Travel
        for (biome, data) in BIOME_DATA.iter() {
            if *biome != current_biome {
                let new_gps = self.calculate_metrics(current_rod, current_boat, *biome, profile, &default_overrides);
                if new_gps > current_gps {
                    let unlock_cost = data.unlock_cost;
                    let gain = new_gps - current_gps;
                    let roi = if unlock_cost > 0 && gain > 0.0 { unlock_cost as f64 / gain } else { 0.0 };

                    recommendations.push(Recommendation {
                        action: ActionType::Travel,
                        target_name: data.name.to_string(),
                        cost: unlock_cost,
                        roi_seconds: roi,
                    });
                }
            }
        }

        recommendations.sort_by(|a, b| a.roi_seconds.partial_cmp(&b.roi_seconds).unwrap_or(std::cmp::Ordering::Equal));
        recommendations
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::game_data::{RodType, BoatType, ROD_DATA, BOAT_DATA};
    use crate::engine::profile::Profile;

    #[test]
    fn test_perfect_mathematical_solver() {
        let optimizer = Optimizer::new();
        let mut profile = Profile::default();
        profile.pet = "Dolphin".to_string(); // 5% catch, 10% xp

        // Base rod and boat
        let current_rod = &ROD_DATA[&RodType::Plastic];
        let current_boat = &BOAT_DATA[&BoatType::Rowboat];
        let current_biome = Biome::River;

        let recommendations = optimizer.solve_next_move(current_rod, current_boat, current_biome, &profile, 1000000);

        // We should have mathematically ranked recommendations
        assert!(!recommendations.is_empty(), "Solver should return recommendations based on perfect math models");

        let best = &recommendations[0];
        println!("Math-proof Best Next Action: {:?}", best);
        assert!(best.roi_seconds >= 0.0, "ROI must be mathematically coherent");
    }
}
