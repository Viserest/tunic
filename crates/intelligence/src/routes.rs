use std::collections::HashMap;

use router::{Request, Response, Router};
use utils::{Value, json_obj};

use crate::{MathError, forms, formulas, integrate, limit, parse, quantity, units};

fn arg<'a>(req: &'a Request, body: &'a Value, name: &str) -> Option<String> {
    req.query_param(name).map(String::from).or_else(|| {
        body.get(name).and_then(|v| {
            v.as_str()
                .map(String::from)
                .or_else(|| v.as_f64().map(|f| f.to_string()))
        })
    })
}

fn num(req: &Request, body: &Value, name: &str) -> Result<f64, Response> {
    let s = arg(req, body, name)
        .ok_or_else(|| Response::bad_request(format!("`{name}` is required")))?;
    // numbers may themselves be expressions such as `pi/2`
    parse(&s)
        .and_then(|e| e.eval(&HashMap::new()))
        .map_err(|e| Response::bad_request(format!("`{name}`: {e}")))
}

/// All string parameters (query string and json body) except the named ones.
fn string_params(req: &Request, body: &Value, skip: &[&str]) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for (k, v) in &req.query {
        if !skip.contains(&k.as_str()) {
            m.insert(k.clone(), v.clone());
        }
    }
    if let Some(o) = body
        .get("vars")
        .and_then(|v| v.as_object())
        .or_else(|| body.as_object())
    {
        for (k, v) in o {
            if skip.contains(&k.as_str()) || k == "vars" {
                continue;
            }
            if let Some(s) = v
                .as_str()
                .map(String::from)
                .or_else(|| v.as_f64().map(|f| f.to_string()))
            {
                m.insert(k.clone(), s);
            }
        }
    }
    m
}

fn formula_json(f: &formulas::Formula) -> Value {
    json_obj! {"id" => f.id, "name" => f.name, "category" => f.category, "equation" => f.equation,
    "variables" => f.vars.iter().map(|v| json_obj! {"symbol" => v.symbol, "unit" => v.unit, "description" => v.description, "default" => v.default.map(Value::Float).unwrap_or(Value::Null)}).collect::<Vec<_>>()}
}

fn fail(e: MathError) -> Response {
    Response::bad_request(e.to_string())
}

/// `GET|POST /intelligence/calc|derive|integrate|limit` with `expr` (query string or json body).
/// Extra variables for `calc` are passed as further parameters (`?expr=x*y&x=2&y=3`).
pub fn router() -> Router {
    let wrap = |f: fn(&Request, &Value) -> Response| {
        move |req: &Request| {
            let body = if req.body.is_empty() {
                Value::object()
            } else {
                req.json().unwrap_or_else(|_| Value::object())
            };
            f(req, &body)
        }
    };
    let calc = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let e = match parse(&src) {
            Ok(e) => e,
            Err(e) => return fail(e),
        };
        let mut vars = HashMap::new();
        for (k, v) in req.query.iter().filter(|(k, _)| k != "expr") {
            if let Ok(n) = v.parse::<f64>() {
                vars.insert(k.clone(), n);
            }
        }
        if let Some(o) = body.get("vars").and_then(|v| v.as_object()) {
            for (k, v) in o {
                if let Some(n) = v.as_f64() {
                    vars.insert(k.clone(), n);
                }
            }
        }
        match e.eval(&vars) {
            Ok(v) => Response::json(&json_obj! {"expr" => e.to_string(), "result" => v}),
            Err(e) => fail(e),
        }
    });
    let derive = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let var = arg(req, body, "var").unwrap_or_else(|| "x".into());
        match parse(&src).and_then(|e| e.derivative(&var)) {
            Ok(d) => Response::json(&json_obj! {"var" => var, "derivative" => d.to_string()}),
            Err(e) => fail(e),
        }
    });
    let integ = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let var = arg(req, body, "var").unwrap_or_else(|| "x".into());
        let (a, b) = match (num(req, body, "from"), num(req, body, "to")) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(r), _) | (_, Err(r)) => return r,
        };
        match parse(&src).and_then(|e| integrate(&e, &var, a, b)) {
            Ok(v) => {
                Response::json(&json_obj! {"var" => var, "from" => a, "to" => b, "result" => v})
            }
            Err(e) => fail(e),
        }
    });
    let lim = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let var = arg(req, body, "var").unwrap_or_else(|| "x".into());
        let at = match num(req, body, "at") {
            Ok(a) => a,
            Err(r) => return r,
        };
        match parse(&src).and_then(|e| limit(&e, &var, at)) {
            Ok(v) => Response::json(&json_obj! {"var" => var, "at" => at, "result" => v}),
            Err(e) => fail(e),
        }
    });

    // ---- units, formulas and math forms
    let units = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let analysis = match quantity::analyze(&src) {
            Ok(a) => a,
            Err(e) => return fail(e),
        };
        let vars = string_params(req, body, &["expr", "to"]);
        let mut out = json_obj! {"expr" => src.as_str(), "unit" => analysis.unit_long.as_str(), "unit_short" => analysis.unit_short.as_str()};
        match quantity::eval_quantity(&src, &vars) {
            Ok(q) => {
                out.set("value", q.value);
                out.set("unit", q.unit_name());
                out.set("text", q.display());
                if let Some(to) = arg(req, body, "to") {
                    match q.to(&to) {
                        Ok(v) => out.set("converted", json_obj! {"value" => v, "unit" => to}),
                        Err(e) => return fail(e),
                    }
                }
            }
            // only units were asked for: no values given
            Err(MathError::Eval(m)) if m.starts_with("no value") && vars.is_empty() => {}
            Err(e) => return fail(e),
        }
        Response::json(&out)
    });
    let convert = wrap(|req, body| {
        let (v, from, to) = match (
            num(req, body, "value"),
            arg(req, body, "from"),
            arg(req, body, "to"),
        ) {
            (Ok(v), Some(f), Some(t)) => (v, f, t),
            (Err(r), _, _) => return r,
            _ => return Response::bad_request("`value`, `from` and `to` are required"),
        };
        match units::convert(v, &from, &to) {
            Ok(r) => {
                Response::json(&json_obj! {"value" => v, "from" => from, "to" => to, "result" => r})
            }
            Err(e) => fail(e),
        }
    });
    let formulas_list = wrap(|req, body| {
        let cat = arg(req, body, "category");
        let list: Vec<Value> = formulas::FORMULAS
            .iter()
            .filter(|f| cat.as_deref().is_none_or(|c| f.category == c))
            .map(formula_json)
            .collect();
        Response::json(&json_obj! {"formulas" => list})
    });
    let formula_one = |req: &Request| match req.param("id").and_then(formulas::find) {
        Some(f) => Response::json(&formula_json(f)),
        None => Response::not_found(),
    };
    let solve = wrap(|req, body| {
        let (Some(id), Some(target)) = (arg(req, body, "formula"), arg(req, body, "for")) else {
            return Response::bad_request("`formula` and `for` are required");
        };
        let Some(f) = formulas::find(&id) else {
            return Response::error(404, format!("no formula `{id}`"));
        };
        let given = string_params(req, body, &["formula", "for"]);
        match formulas::solve(f, &target, &given) {
            Ok(s) => Response::json(
                &json_obj! {"formula" => f.equation, "variable" => s.variable.as_str(), "value" => s.value, "unit" => s.unit.as_str(), "method" => s.method,
                "inputs" => Value::Object(s.inputs.iter().map(|(k, v)| (k.clone(), Value::Float(*v))).collect())},
            ),
            Err(e) => fail(e),
        }
    });
    let rule = wrap(|req, body| {
        let Some(r) = arg(req, body, "rule") else {
            return Response::json(
                &json_obj! {"rules" => forms::RULES.iter().map(|(n, t)| json_obj! {"rule" => *n, "statement" => *t}).collect::<Vec<_>>()},
            );
        };
        match forms::apply_rule(
            &r,
            &arg(req, body, "f").unwrap_or_default(),
            &arg(req, body, "g").unwrap_or_default(),
            &arg(req, body, "var").unwrap_or_else(|| "x".into()),
        ) {
            Ok(v) => Response::json(&v),
            Err(e) => fail(e),
        }
    });
    let series = wrap(|req, body| {
        let Some(kind) = arg(req, body, "kind") else {
            return Response::json(
                &json_obj! {"series" => forms::SERIES.iter().map(|(n, t)| json_obj! {"kind" => *n, "formula" => *t}).collect::<Vec<_>>()},
            );
        };
        let x = match num(req, body, "x") {
            Ok(x) => x,
            Err(r) => return r,
        };
        let n = arg(req, body, "terms")
            .and_then(|s| s.parse().ok())
            .unwrap_or(8usize);
        match forms::series(&kind, x, n) {
            Ok(s) => Response::json(
                &json_obj! {"kind" => s.kind.as_str(), "x" => x, "terms" => s.terms, "sum" => s.sum, "exact" => s.exact, "error" => s.error},
            ),
            Err(e) => fail(e),
        }
    });
    let taylor = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let var = arg(req, body, "var").unwrap_or_else(|| "x".into());
        let at = num(req, body, "at").unwrap_or(0.0);
        let order = arg(req, body, "order")
            .and_then(|s| s.parse().ok())
            .unwrap_or(6usize);
        match forms::taylor(&src, &var, at, order) {
            Ok(c) => Response::json(
                &json_obj! {"expr" => src.as_str(), "at" => at, "order" => order, "polynomial" => forms::taylor_text(&c, &var, at), "coefficients" => c},
            ),
            Err(e) => fail(e),
        }
    });
    let series_sum = wrap(|req, body| {
        let (Some(term), Some(from), Some(to)) = (
            arg(req, body, "term"),
            arg(req, body, "from").and_then(|s| s.parse().ok()),
            arg(req, body, "to").and_then(|s| s.parse().ok()),
        ) else {
            return Response::bad_request("`term`, `from` and `to` are required");
        };
        let var = arg(req, body, "var").unwrap_or_else(|| "n".into());
        match forms::series_sum(&term, &var, from, to) {
            Ok(v) => {
                Response::json(&json_obj! {"term" => term, "from" => from, "to" => to, "sum" => v})
            }
            Err(e) => fail(e),
        }
    });
    let trig = wrap(|req, body| {
        let a = match num(req, body, "angle") {
            Ok(a) => a,
            Err(r) => return r,
        };
        match forms::trig(a, &arg(req, body, "unit").unwrap_or_else(|| "deg".into())) {
            Ok(v) => Response::json(&v),
            Err(e) => fail(e),
        }
    });
    let quad = wrap(|req, body| {
        let (a, b, c) = match (
            num(req, body, "a"),
            num(req, body, "b"),
            num(req, body, "c"),
        ) {
            (Ok(a), Ok(b), Ok(c)) => (a, b, c),
            (Err(r), _, _) | (_, Err(r), _) | (_, _, Err(r)) => return r,
        };
        match forms::quadratic(a, b, c) {
            Ok((disc, r)) => {
                let roots = match r {
                    forms::Roots::Two(x, y) => {
                        json_obj! {"kind" => "two real roots", "x1" => x, "x2" => y}
                    }
                    forms::Roots::One(x) => json_obj! {"kind" => "one real root", "x1" => x},
                    forms::Roots::Complex(re, im) => {
                        json_obj! {"kind" => "two complex roots", "real" => re, "imaginary" => im, "text" => format!("{re} +/- {im}i")}
                    }
                };
                Response::json(&json_obj! {"discriminant" => disc, "roots" => roots})
            }
            Err(e) => fail(e),
        }
    });
    let roots = wrap(|req, body| {
        let Some(src) = arg(req, body, "expr") else {
            return Response::bad_request("`expr` is required");
        };
        let (from, to) = (
            num(req, body, "from").unwrap_or(-100.0),
            num(req, body, "to").unwrap_or(100.0),
        );
        match forms::roots(
            &src,
            &arg(req, body, "var").unwrap_or_else(|| "x".into()),
            from,
            to,
        ) {
            Ok(r) => {
                Response::json(&json_obj! {"expr" => src, "from" => from, "to" => to, "roots" => r})
            }
            Err(e) => fail(e),
        }
    });
    let geometry = wrap(|req, body| {
        let Some(shape) = arg(req, body, "shape") else {
            return Response::bad_request("`shape` is required");
        };
        let params = string_params(req, body, &["shape"]);
        match forms::geometry(&shape, &params) {
            Ok(v) => Response::json(&v),
            Err(e) => fail(e),
        }
    });
    let form_list = |_: &Request| {
        Response::json(&json_obj! {"forms" => vec![
            json_obj! {"form" => "geometry", "endpoint" => "/intelligence/geometry?shape=circle&r=2_m", "also" => "formulas?category=geometry"},
            json_obj! {"form" => "trig", "endpoint" => "/intelligence/trig?angle=30&unit=deg", "also" => "formulas?category=trig"},
            json_obj! {"form" => "algebra", "endpoint" => "/intelligence/quadratic?a=1&b=-3&c=2", "also" => "/intelligence/roots?expr=x^3-x, formulas?category=algebra"},
            json_obj! {"form" => "limit", "endpoint" => "/intelligence/limit?expr=sin(x)/x&at=0"},
            json_obj! {"form" => "derive", "endpoint" => "/intelligence/derive?expr=x^2*sin(x)", "also" => "/intelligence/rules"},
            json_obj! {"form" => "integral", "endpoint" => "/intelligence/integrate?expr=x^2&from=0&to=3"},
            json_obj! {"form" => "series", "endpoint" => "/intelligence/series?kind=cos&x=1&terms=8", "also" => "/intelligence/taylor, /intelligence/series-sum"},
            json_obj! {"form" => "units", "endpoint" => "/intelligence/units?expr=a_meter/b_second", "also" => "/intelligence/convert, /intelligence/solve?formula=newton-second-law&for=F&m=2_kg&a=3"},
        ]})
    };
    Router::new()
        .any("/intelligence/calc", calc)
        .any("/intelligence/derive", derive)
        .any("/intelligence/integrate", integ)
        .any("/intelligence/limit", lim)
        .any("/intelligence/units", units)
        .any("/intelligence/convert", convert)
        .any("/intelligence/formulas", formulas_list)
        .get("/intelligence/formulas/:id", formula_one)
        .any("/intelligence/solve", solve)
        .any("/intelligence/rules", rule)
        .any("/intelligence/series", series)
        .any("/intelligence/taylor", taylor)
        .any("/intelligence/series-sum", series_sum)
        .any("/intelligence/trig", trig)
        .any("/intelligence/quadratic", quad)
        .any("/intelligence/roots", roots)
        .any("/intelligence/geometry", geometry)
        .get("/intelligence/forms", form_list)
        .tagged("intelligence/apis")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(path: &str) -> Value {
        router().handle(Request::get(path)).json_body().unwrap()
    }

    #[test]
    fn endpoints() {
        assert_eq!(
            get("/intelligence/calc?expr=2%2B3*x&x=4")
                .get("result")
                .unwrap()
                .as_f64(),
            Some(14.0)
        );
        assert_eq!(
            get("/intelligence/derive?expr=x%5E2")
                .get("derivative")
                .unwrap()
                .as_str(),
            Some("2*x")
        );
        let i = get("/intelligence/integrate?expr=x%5E2&from=0&to=3");
        assert!((i.get("result").unwrap().as_f64().unwrap() - 9.0).abs() < 1e-8);
        assert_eq!(
            get("/intelligence/limit?expr=sin(x)%2Fx&at=0")
                .get("result")
                .unwrap()
                .as_f64(),
            Some(1.0)
        );
        let pi = get("/intelligence/integrate?expr=sin(x)&from=0&to=pi");
        assert!((pi.get("result").unwrap().as_f64().unwrap() - 2.0).abs() < 1e-8);
    }

    #[test]
    fn units_formulas_and_forms_over_http() {
        let u = get("/intelligence/units?expr=a_meter%2Fb_second");
        assert_eq!(u.get("unit").unwrap().as_str(), Some("meter|second"));
        assert!(
            u.get("value").is_none(),
            "no values given: only the unit is reported"
        );
        let u =
            get("/intelligence/units?expr=a_meter%2Fb_second&a_meter=100&b_second=10&to=km%7Ch");
        assert_eq!(u.get("text").unwrap().as_str(), Some("10 meter|second"));
        assert!((u.path("converted.value").unwrap().as_f64().unwrap() - 36.0).abs() < 1e-9);
        assert!(
            get("/intelligence/convert?value=1&from=mile&to=km")
                .get("result")
                .unwrap()
                .as_f64()
                .unwrap()
                > 1.6
        );
        assert!(
            get("/intelligence/formulas")
                .get("formulas")
                .unwrap()
                .as_array()
                .unwrap()
                .len()
                >= 30
        );
        assert_eq!(
            get("/intelligence/formulas?category=geometry")
                .get("formulas")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f.get("category").unwrap().as_str() == Some("geometry")),
            true
        );
        assert_eq!(
            get("/intelligence/formulas/ohms-law")
                .get("equation")
                .unwrap()
                .as_str(),
            Some("V = I*R")
        );
        let s = get("/intelligence/solve?formula=newton-second-law&for=F&m=2_kg&a=3");
        assert_eq!(
            (
                s.get("value").unwrap().as_f64(),
                s.get("unit").unwrap().as_str()
            ),
            (Some(6.0), Some("N"))
        );
        assert_eq!(
            get("/intelligence/rules?rule=product&f=x&g=x")
                .get("result")
                .unwrap()
                .as_str()
                .is_some(),
            true
        );
        assert!(
            get("/intelligence/series?kind=cos&x=1&terms=8")
                .get("error")
                .unwrap()
                .as_f64()
                .unwrap()
                < 1e-9
        );
        assert_eq!(
            get("/intelligence/taylor?expr=cos(x)&order=4")
                .get("polynomial")
                .unwrap()
                .as_str(),
            Some("1 - 0.5*x^2 + 0.0416666667*x^4")
        );
        assert_eq!(
            get("/intelligence/quadratic?a=1&b=-3&c=2")
                .path("roots.x2")
                .unwrap()
                .as_f64(),
            Some(2.0)
        );
        assert!(
            (get("/intelligence/trig?angle=30")
                .get("sin")
                .unwrap()
                .as_f64()
                .unwrap()
                - 0.5)
                .abs()
                < 1e-12
        );
        assert!(
            (get("/intelligence/geometry?shape=circle&r=2_m")
                .path("area.value")
                .unwrap()
                .as_f64()
                .unwrap()
                - 12.566370614359172)
                .abs()
                < 1e-9
        );
        assert_eq!(
            get("/intelligence/roots?expr=x%5E2-4&from=-5&to=5")
                .get("roots")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            get("/intelligence/forms")
                .get("forms")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            8
        );
        let r = router();
        assert_eq!(
            r.handle(Request::get("/intelligence/formulas/nope")).status,
            404
        );
        assert_eq!(
            r.handle(Request::get("/intelligence/units?expr=5_m%2B3_s"))
                .status,
            400
        );
        assert_eq!(
            r.handle(Request::get(
                "/intelligence/solve?formula=ohms-law&for=V&I=2_s"
            ))
            .status,
            400
        );
    }

    #[test]
    fn bad_input_is_a_400_not_a_crash() {
        let r = router();
        assert_eq!(r.handle(Request::get("/intelligence/calc")).status, 400);
        assert_eq!(
            r.handle(Request::get("/intelligence/calc?expr=1%2F0"))
                .status,
            400
        );
        assert_eq!(
            r.handle(Request::get("/intelligence/integrate?expr=x&from=a"))
                .status,
            400
        );
        let post = r.handle(Request::post(
            "/intelligence/calc",
            r#"{"expr":"x*y","vars":{"x":2,"y":3}}"#,
        ));
        assert_eq!(
            post.json_body().unwrap().get("result").unwrap().as_f64(),
            Some(6.0)
        );
    }
}
