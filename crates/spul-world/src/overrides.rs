//! The world one test runs in: the `[world]` table with the overrides
//! whose `tests` glob matches the test's name applied in order. A later
//! value wins field by field, `fixtures` merge by name, and `pass_through`
//! and `polls` replace the list.

use spul_protocol::world::World;

use crate::glob;

/// The world `test` runs in. `overrides` is cleared in the result.
pub fn for_test(world: &World, test: &str) -> World {
    let mut out = World {
        overrides: None,
        ..world.clone()
    };
    let overrides = world.overrides.as_deref().unwrap_or_default();
    for o in overrides.iter().filter(|o| glob::matches(&o.tests, test)) {
        if let Some(fixtures) = &o.fixtures {
            let mine = out.fixtures.get_or_insert_with(Default::default);
            mine.extend(fixtures.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Some(tapes) = &o.tapes {
            let mine = out.tapes.get_or_insert_with(Default::default);
            replace(&mut mine.dir, &tapes.dir);
            replace(&mut mine.slice, &tapes.slice);
            replace(&mut mine.requests, &tapes.requests);
            replace(&mut mine.varies, &tapes.varies);
        }
        replace(&mut out.pass_through, &o.pass_through);
        replace(&mut out.polls, &o.polls);
        if let Some(clock) = &o.clock {
            let mine = out.clock.get_or_insert_with(Default::default);
            replace(&mut mine.mode, &clock.mode);
            replace(&mut mine.start, &clock.start);
            replace(&mut mine.soon_ms, &clock.soon_ms);
        }
        replace(&mut out.seed, &o.seed);
        if let Some(device) = &o.device {
            let mine = out.device.get_or_insert_with(Default::default);
            replace(&mut mine.locale, &device.locale);
            replace(&mut mine.timezone, &device.timezone);
            replace(&mut mine.viewport, &device.viewport);
            replace(&mut mine.color_scheme, &device.color_scheme);
            replace(&mut mine.reduced_motion, &device.reduced_motion);
            replace(&mut mine.user_agent, &device.user_agent);
            replace(&mut mine.touch, &device.touch);
            replace(&mut mine.location, &device.location);
            if let Some(permissions) = &device.permissions {
                let mine = mine.permissions.get_or_insert_with(Default::default);
                mine.extend(
                    permissions
                        .iter()
                        .map(|(name, answer)| (name.clone(), *answer)),
                );
            }
        }
        if let Some(headers) = &o.headers {
            let mine = out.headers.get_or_insert_with(Default::default);
            // HTTP knows a header by its name in any case.
            mine.retain(|name, _| !headers.keys().any(|k| k.eq_ignore_ascii_case(name)));
            mine.extend(headers.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Some(cookies) = &o.cookies {
            let mine = out.cookies.get_or_insert_with(Default::default);
            mine.extend(cookies.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        replace(&mut out.snapshot, &o.snapshot);
        replace(&mut out.slice, &o.slice);
        replace(&mut out.faults, &o.faults);
    }
    out
}

/// A field the override gives replaces the table's.
fn replace<T: Clone>(mine: &mut Option<T>, theirs: &Option<T>) {
    if theirs.is_some() {
        mine.clone_from(theirs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spul_protocol::world::{
        ClockDecl, ClockMode, Device, Fault, Fixture, FixtureResponse, PermissionAnswer,
        RequestMatch, TapesDecl, Viewport, WorldOverride,
    };
    use std::collections::BTreeMap;

    fn fixture(url: &str, status: u16) -> Fixture {
        Fixture {
            matches: RequestMatch {
                method: None,
                url: url.into(),
            },
            response: FixtureResponse {
                status: Some(status),
                ..Default::default()
            },
        }
    }

    fn world() -> World {
        World {
            pass_through: Some(vec!["localhost:*".into()]),
            fixtures: Some(BTreeMap::from([
                ("a".into(), fixture("https://a.test/*", 200)),
                ("b".into(), fixture("https://b.test/*", 200)),
            ])),
            device: Some(Device {
                locale: Some("en-GB".into()),
                timezone: Some("UTC".into()),
                permissions: Some(BTreeMap::from([
                    ("camera".into(), PermissionAnswer::Granted),
                    ("notifications".into(), PermissionAnswer::Granted),
                ])),
                ..Default::default()
            }),
            headers: Some(BTreeMap::from([
                ("x-a".into(), "1".into()),
                ("x-b".into(), "1".into()),
            ])),
            cookies: Some(BTreeMap::from([
                ("consent".into(), "none".into()),
                ("flag".into(), "1".into()),
            ])),
            seed: Some(1),
            overrides: Some(vec![
                WorldOverride {
                    tests: "npm:@spul/e2e::network *".into(),
                    pass_through: Some(vec![]),
                    fixtures: Some(BTreeMap::from([(
                        "b".into(),
                        fixture("https://b.test/*", 500),
                    )])),
                    device: Some(Device {
                        locale: None,
                        timezone: Some("Europe/London".into()),
                        viewport: Some(Viewport {
                            width: 390,
                            height: 844,
                            device_pixel_ratio: None,
                        }),
                        permissions: Some(BTreeMap::from([(
                            "camera".into(),
                            PermissionAnswer::Denied,
                        )])),
                        ..Default::default()
                    }),
                    headers: Some(BTreeMap::from([("X-B".into(), "2".into())])),
                    cookies: Some(BTreeMap::from([("consent".into(), "all".into())])),
                    ..Default::default()
                },
                WorldOverride {
                    tests: "*failed*".into(),
                    seed: Some(7),
                    clock: Some(ClockDecl {
                        mode: Some(ClockMode::Real),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        }
    }

    #[test]
    fn a_test_no_override_names_gets_the_table() {
        let w = for_test(&world(), "npm:@spul/e2e::runs list");
        assert_eq!(w.overrides, None);
        assert_eq!(w.pass_through, world().pass_through);
        assert_eq!(w.seed, Some(1));
    }

    #[test]
    fn overrides_apply_in_order_field_by_field() {
        let w = for_test(
            &world(),
            "npm:@spul/e2e::network log shows a failed request",
        );
        assert_eq!(w.pass_through, Some(vec![]));
        let fixtures = w.fixtures.unwrap();
        assert_eq!(fixtures["a"].response.status, Some(200));
        assert_eq!(fixtures["b"].response.status, Some(500));
        let device = w.device.unwrap();
        assert_eq!(device.locale.as_deref(), Some("en-GB"));
        assert_eq!(device.timezone.as_deref(), Some("Europe/London"));
        assert_eq!(device.viewport.unwrap().width, 390);
        let answers: Vec<_> = device.permissions.unwrap().into_iter().collect();
        assert_eq!(
            answers,
            [
                ("camera".to_owned(), PermissionAnswer::Denied),
                ("notifications".to_owned(), PermissionAnswer::Granted),
            ]
        );
        let headers: Vec<_> = w.headers.unwrap().into_iter().collect();
        assert_eq!(
            headers,
            [("X-B".into(), "2".into()), ("x-a".into(), "1".into())]
        );
        let cookies: Vec<_> = w.cookies.unwrap().into_iter().collect();
        assert_eq!(
            cookies,
            [
                ("consent".into(), "all".into()),
                ("flag".into(), "1".into())
            ]
        );
        assert_eq!(w.seed, Some(7));
        assert_eq!(w.clock.unwrap().mode, Some(ClockMode::Real));
        assert_eq!(w.overrides, None);
    }

    #[test]
    fn an_override_picks_the_slice_and_its_faults() {
        let mut table = world();
        table.slice = Some("everything".into());
        let fault = Fault::Partition {
            between: ["cart".into(), "pricing".into()],
            from_start: None,
        };
        table.overrides = Some(vec![WorldOverride {
            tests: "a*".into(),
            slice: Some("checkout".into()),
            faults: Some(vec![fault.clone()]),
            ..Default::default()
        }]);
        let a = for_test(&table, "a");
        assert_eq!(a.slice.as_deref(), Some("checkout"));
        assert_eq!(a.faults, Some(vec![fault]));
        let b = for_test(&table, "b");
        assert_eq!(b.slice.as_deref(), Some("everything"));
        assert_eq!(b.faults, None);
    }

    #[test]
    fn an_override_picks_the_slice_a_tape_is_recorded_from() {
        let mut table = world();
        let from = |slice: &str| TapesDecl {
            slice: Some(slice.into()),
            ..Default::default()
        };
        table.tapes = Some(TapesDecl {
            dir: Some("kept".into()),
            ..from("everything")
        });
        table.overrides = Some(vec![WorldOverride {
            tests: "a*".into(),
            tapes: Some(from("checkout")),
            ..Default::default()
        }]);
        let a = for_test(&table, "a").tapes.unwrap();
        assert_eq!(a.slice.as_deref(), Some("checkout"));
        assert_eq!(a.dir.as_deref(), Some("kept"));
        let b = for_test(&table, "b").tapes.unwrap();
        assert_eq!(b.slice.as_deref(), Some("everything"));
    }

    #[test]
    fn a_later_clock_start_keeps_an_earlier_mode() {
        let mut table = world();
        table.clock = Some(ClockDecl {
            mode: Some(ClockMode::Virtual),
            start: Some("2026-01-01T00:00:00Z".into()),
            soon_ms: Some(20),
        });
        table.overrides = Some(vec![WorldOverride {
            tests: "*".into(),
            clock: Some(ClockDecl {
                mode: None,
                start: Some("2027-01-01T00:00:00Z".into()),
                soon_ms: Some(0),
            }),
            ..Default::default()
        }]);
        let clock = for_test(&table, "t").clock.unwrap();
        assert_eq!(clock.mode, Some(ClockMode::Virtual));
        assert_eq!(clock.start.as_deref(), Some("2027-01-01T00:00:00Z"));
        assert_eq!(clock.soon_ms, Some(0));
    }
}
