use super::*;
use axum::{
    Router,
    extract::Query,
    http::HeaderMap,
    routing::{get, patch},
};
use std::collections::HashMap;

const REGION: &str = "asia-southeast1";
const PARENT: &str = "projects/123/locations/global";
const L4: &str = "GPUS-PER-GPU-FAMILY-per-project-region";

fn input() -> Increase {
    serde_json::from_value(
        json!({"scope":"regional","target":2,"project":"demo-project",
        "machine":"g2-standard-8","zone":"asia-southeast1-a","email":"test@example.org",
        "confirm":true,"reason":"Test inference"}),
    )
    .unwrap()
}

fn quota() -> Quota {
    Quota {
        limit: 0.,
        usage: 0.,
        remaining: 0.,
    }
}

#[test]
fn only_standard_gpu_quotas_in_requested_region() {
    for gpu in ["NVIDIA_A100_GPUS", "NVIDIA_T4_GPUS"] {
        let metric = format!("{SERVICE}/{}", gpu.to_ascii_lowercase());
        let infos = json!([
            {"metric":format!("{SERVICE}/preemptible_{}",gpu.to_ascii_lowercase()),"quotaId":"spot","dimensions":["region"]},
            {"metric":metric,"quotaId":"regional","dimensions":["region"]}]);
        let prefs = json!([
            {"service":SERVICE,"quotaId":"regional","dimensions":{"region":"us-central1"},"reconciling":true},
            {"service":SERVICE,"quotaId":"regional","dimensions":{"region":REGION},"quotaConfig":{"preferredValue":"2","grantedValue":"2"}}
        ]);
        let s = Scope::resolve(
            quota(),
            gpu,
            REGION,
            infos.as_array().unwrap(),
            prefs.as_array().unwrap(),
        );
        assert_eq!(s.quota_id, "regional");
        assert_eq!(s.dimensions, json!({"region":REGION}));
        assert_eq!(s.request.unwrap().status, "approved");
        assert!(
            Scope::resolve(quota(), gpu, REGION, &infos.as_array().unwrap()[..1], &[])
                .blocked
                .is_some()
        );
    }
    assert!(eligibility(&json!({"isFixed":true})).is_some());
    assert!(
        eligibility(
            &json!({"quotaIncreaseEligibility":{"ineligibilityReason":"NO_VALID_BILLING_ACCOUNT"}})
        )
        .unwrap()
        .contains("billing")
    );
    assert!(eligibility(&json!({"quotaIncreaseEligibility":{"isEligible":true}})).is_none());
}

#[test]
fn distinguishes_in_progress_full_partial_and_rejected_increases() {
    let mut pref = json!({"quotaConfig":{"preferredValue":"5","grantedValue":"5",
        "annotations":{"llmd-baseline":"2","llmd-target":"5"}},"reconciling":true});
    assert_eq!(summary(&pref).unwrap().status, "pending");
    pref.as_object_mut().unwrap().remove("reconciling");
    for (value, expected) in [
        (json!("5"), "approved"),
        (json!(3), "partial"),
        (json!("2"), "denied"),
        (Value::Null, "closed"),
    ] {
        pref["quotaConfig"]["grantedValue"] = value;
        assert_eq!(summary(&pref).unwrap().status, expected);
    }
}

#[tokio::test]
async fn reads_paged_google_status_creates_and_updates_only_the_intended_preference() {
    let pref_path = format!("/{PARENT}/quotaPreferences");
    let app=Router::new()
        .route("/projects/demo-project",get(||async{
            Json(json!({"quotas":[{"metric":"GPUS_ALL_REGIONS","limit":1,"usage":1}]}))
        }))
        .route("/projects/demo-project/regions/asia-southeast1",get(||async{
            Json(json!({"quotas":[{"metric":"NVIDIA_L4_GPUS","limit":0,"usage":0}]}))
        }))
        .route(&format!("/{PARENT}/services/compute.googleapis.com/quotaInfos"),
            get(|Query(params):Query<HashMap<String,String>>|async move{
                if params.contains_key("pageToken"){
                    assert_eq!(params["pageToken"],"page/2");
                    Json(json!({"quotaInfos":[{"metric":"compute.googleapis.com/gpus_per_gpu_family",
                        "quotaId":L4,"dimensions":["gpu_family","region"]}]}))
                } else {
                    Json(json!({"quotaInfos":[{"metric":"compute.googleapis.com/gpus_all_regions",
                        "quotaId":"all"}],"nextPageToken":"page/2"}))
                }
            }))
        .route(&pref_path,get(||async{Json(json!({"quotaPreferences":[
            {"name":format!("{PARENT}/quotaPreferences/old"),"service":SERVICE,"quotaId":"all",
                "etag":"prev","quotaConfig":{"preferredValue":"1","grantedValue":"1","annotations":{"original":"kept"}}},
            {"service":SERVICE,"quotaId":L4,"dimensions":{"region":REGION,"gpu_family":"NVIDIA_H100"},
                "quotaConfig":{"preferredValue":"10"},"reconciling":true}
        ]}))}).post(|headers:HeaderMap,Json(mut body):Json<Value>|async move{
            assert_eq!(headers["authorization"],"Bearer fake");
            assert_eq!(headers["x-goog-user-project"],"demo-project");
            assert_eq!(body["dimensions"],json!({"gpu_family":"NVIDIA_L4","region":REGION}));
            assert_eq!(body["quotaId"],L4);
            assert_eq!(body["quotaConfig"]["preferredValue"],"2");
            assert_eq!(body["contactEmail"],"test@example.org");
            assert_eq!(body["justification"],"Test inference");
            body["reconciling"]=json!(true);
            body["quotaConfig"]["traceId"]=json!("tracking");
            Json(body)
        }))
        .route(&format!("{pref_path}/old"),patch(|Query(params):Query<HashMap<String,String>>,Json(mut body):Json<Value>|async move{
            assert!(params["updateMask"].contains("quotaConfig.preferredValue"));
            assert!(!params.contains_key("ignoreSafetyChecks"));
            assert_eq!(body["etag"],"prev");
            assert_eq!(body["quotaId"],"all");
            assert_eq!(body["dimensions"],json!({}));
            assert_eq!(body["quotaConfig"]["annotations"]["original"],"kept");
            body["quotaConfig"]["grantedValue"]=json!("2");
            Json(body)
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let api = Client {
        http: &http,
        project: "demo-project",
        parent: PARENT.into(),
        root: &root,
        token: "fake".into(),
    };
    let mut report = api
        .read("NVIDIA_L4_GPUS", REGION, &format!("{root}/projects"))
        .await
        .unwrap();
    assert!(report.regional.request.is_none());
    let mut request = input();
    api.submit(&mut report.regional, request.target, &request.details)
        .await
        .unwrap();
    assert!(
        api.submit(&mut report.regional, request.target, &request.details)
            .await
            .is_err()
    );
    request.scope = "global".into();
    request.target = 1;
    assert!(
        api.submit(&mut report.global, request.target, &request.details)
            .await
            .is_err()
    );
    request.target = 2;
    api.submit(&mut report.global, request.target, &request.details)
        .await
        .unwrap();
    assert!(
        api.submit(&mut report.global, request.target, &request.details)
            .await
            .is_err()
    );
    let result = json!(report);
    assert_eq!(result["global"]["request"]["status"], "approved");
    assert_eq!(result["global"]["limit"], 1.0);
    assert_eq!(result["regional"]["request"]["status"], "pending");
    assert_eq!(result["regional"]["request"]["id"], "tracking");
    assert!(!result.to_string().contains("test@example.org"));
    task.abort();
}

#[tokio::test]
async fn combined_request_keeps_partial_success_and_retries_only_missing_quotas() {
    use axum::routing::post;
    use std::sync::{Arc, Mutex};

    let writes = Arc::new(Mutex::new(Vec::new()));
    let log = writes.clone();
    let app = Router::new().route(
        &format!("/{PARENT}/quotaPreferences"),
        post(move |Json(mut body): Json<Value>| {
            let log = log.clone();
            async move {
                let mut log = log.lock().unwrap();
                let first_regional = body["quotaId"] == L4 && !log.contains(&L4.to_owned());
                let id = body["quotaId"].as_str().unwrap();
                log.push(id.to_owned());
                assert_eq!(body["contactEmail"], "test@example.org");
                assert_eq!(body["justification"], "Gemma 4 inference");
                assert_eq!(
                    body["quotaConfig"]["preferredValue"],
                    if id == L4 { "1" } else { "3" }
                );
                if first_regional {
                    return (
                        StatusCode::FORBIDDEN,
                        Json(json!({"error":{"message":"Denied"}})),
                    );
                }
                body["reconciling"] = json!(true);
                (StatusCode::OK, Json(body))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let api = Client {
        http: &http,
        project: "demo-project",
        parent: PARENT.into(),
        root: &root,
        token: "fake".into(),
    };
    let input: CombinedIncrease = serde_json::from_value(json!({
        "project":"demo-project","zone":"asia-southeast1-a","machine":"g2-standard-8",
        "global":3,"regional":1,"confirm":true,"reason":"Gemma 4 inference","email":"test@example.org"
    })).unwrap();
    let infos = [
        json!({"metric":"compute.googleapis.com/gpus_all_regions","quotaId":"all"}),
        json!({"metric":"compute.googleapis.com/gpus_per_gpu_family","quotaId":L4,"dimensions":["region","gpu_family"]}),
    ];
    let report = |prefs: &[Value]| Report {
        global: Scope::resolve(
            Quota {
                limit: 2.,
                usage: 2.,
                remaining: 0.,
            },
            "GPUS_ALL_REGIONS",
            REGION,
            &infos,
            prefs,
        ),
        regional: Scope::resolve(quota(), "NVIDIA_L4_GPUS", REGION, &infos, prefs),
    };
    let first = api.submit_both(report(&[]), &input).await;
    assert_eq!(first["global"]["sent"], true);
    assert_eq!(first["global"]["quota"]["request"]["status"], "pending");
    assert_eq!(first["regional"]["sent"], false);
    assert!(
        first["regional"]["error"]
            .as_str()
            .unwrap()
            .contains("cloudquotas.quotas.update")
    );
    let pending = json!({"quotaId":"all","service":SERVICE,"reconciling":true,"quotaConfig":{"preferredValue":"3"}});
    let retry = api.submit_both(report(&[pending]), &input).await;
    assert_eq!(retry["global"]["sent"], false);
    assert_eq!(retry["global"]["quota"]["request"]["status"], "pending");
    assert!(retry["global"]["error"].is_null());
    assert_eq!(retry["regional"]["sent"], true);
    assert!(retry["regional"]["error"].is_null());
    let mut fresh = report(&[]);
    fresh.global.quota.remaining = 1.;
    fresh.regional.blocked = Some("Not eligible".into());
    let skipped = api.submit_both(fresh, &input).await;
    assert_eq!(skipped["global"]["sent"], false);
    assert_eq!(skipped["regional"]["error"], "Not eligible");
    let granted = json!({"quotaId":"all","service":SERVICE,"quotaConfig":{"preferredValue":"3","grantedValue":"3"}});
    let mut waiting = report(&[granted]);
    waiting.regional.quota.remaining = 1.;
    let skipped = api.submit_both(waiting, &input).await;
    assert_eq!(skipped["global"]["sent"], false);
    assert_eq!(skipped["global"]["quota"]["request"]["status"], "approved");
    assert_eq!(writes.lock().unwrap().len(), 3);
    task.abort();
}
