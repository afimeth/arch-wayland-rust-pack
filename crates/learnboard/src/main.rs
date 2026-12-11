//! learnboard build <data_dir> <out_dir>
//!
//! data_dir/<course-slug>/meta.json   {"course","term","title"}
//! data_dir/<course-slug>/<id>.json   {"id","title","lecture","duration","segments":[{"start","end","text"}],
//!                                     "ocr":[{"t","text","frame"}]}   (frame = jpg file name, optional)
//! out_dir/index.html                 library (all courses, filter box)
//! out_dir/<course>/index.html        lecture list
//! out_dir/<course>/<id>.html         interactive board: clickable transcript, slide timeline with OCR,
//!                                    key terms, cloze quiz with saved progress. No external requests.

use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Clone)]
struct Seg { start: f64, #[allow(dead_code)] end: f64, text: String }
#[derive(Deserialize, Clone)]
struct Ocr { t: f64, text: String, #[serde(default)] frame: Option<String> }
#[derive(Deserialize, Clone)]
struct Video {
    id: String,
    title: String,
    #[serde(default)] lecture: String,
    #[serde(default)] duration: f64,
    #[serde(default)] segments: Vec<Seg>,
    #[serde(default)] ocr: Vec<Ocr>,
}
#[derive(Deserialize, Default)]
struct Meta { #[serde(default)] course: String, #[serde(default)] term: String, #[serde(default)] title: String }

const STOP: &str = "the a an and or but if then so of to in on at for from by with about as is are was were be been being it its this that these those \
i you he she we they me him her us them my your our their not no yes do does did done have has had will would can could should may might must just \
like also very really kind sort lot lots get got going go goes gonna want wants need needs think thinks say says said know right okay ok well one two \
what which who whom whose when where why how there here than too more most some any all each every both few other such only own same into over under \
up down out off again further once because while during before after above below between through yeah um uh thing things way ways make makes made \
let lets see look looks use used using now actually basically";

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// JSON safe to embed inside <script>.
fn js(v: &serde_json::Value) -> String {
    v.to_string().replace("</", "<\\/").replace("<!--", "<\\!--")
}

#[allow(dead_code)]
fn slug(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    t.split('-').filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-")
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .map(|w| w.trim_matches(|c| c == '\'' || c == '-').to_lowercase())
        .filter(|w| w.len() > 2)
        .collect()
}

fn fmt_t(s: f64) -> String {
    let s = s as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn full_text(v: &Video) -> String {
    let mut t: String = v.segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
    for o in &v.ocr { t.push(' '); t.push_str(&o.text); }
    t
}

/// tf-idf within the course (each lecture is a document). Returns top `n` terms per lecture.
fn key_terms(vids: &[Video], n: usize) -> Vec<Vec<String>> {
    let stop: HashSet<&str> = STOP.split_whitespace().collect();
    let docs: Vec<HashMap<String, f64>> = vids.iter().map(|v| {
        let mut m: HashMap<String, f64> = HashMap::new();
        for w in words(&full_text(v)) { if !stop.contains(w.as_str()) && !w.chars().all(|c| c.is_numeric()) { *m.entry(w).or_default() += 1.0; } }
        m
    }).collect();
    let nd = docs.len().max(1) as f64;
    let mut df: HashMap<&str, f64> = HashMap::new();
    for d in &docs { for k in d.keys() { *df.entry(k.as_str()).or_default() += 1.0; } }
    docs.iter().map(|d| {
        let total: f64 = d.values().sum::<f64>().max(1.0);
        let mut sc: Vec<(&String, f64)> = d.iter().filter(|(_, c)| **c >= 3.0).map(|(k, c)| (k, (c / total) * (1.0 + (nd / df[k.as_str()]).ln()))).collect();
        sc.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(b.0)));
        sc.into_iter().take(n).map(|(k, _)| k.clone()).collect()
    }).collect()
}

/// Cloze questions: sentences that contain exactly one key term; options = that term + 3 distractors.
fn cloze(v: &Video, terms: &[String], max_q: usize) -> Vec<serde_json::Value> {
    let text: String = v.segments.iter().map(|s| s.text.trim()).collect::<Vec<_>>().join(" ");
    let mut out = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    for sent in text.split(|c| c == '.' || c == '?' || c == '!') {
        let sent = sent.trim();
        let ws: Vec<&str> = sent.split_whitespace().collect();
        if ws.len() < 8 || ws.len() > 28 { continue; }
        let lower: Vec<String> = ws.iter().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).collect();
        let hits: Vec<&String> = terms.iter().filter(|t| lower.contains(t)).collect();
        if hits.len() != 1 || used.contains(hits[0]) { continue; }
        let ans = hits[0].clone();
        let blanked: Vec<String> = ws.iter().zip(&lower).map(|(w, l)| if *l == ans { "_____".to_string() } else { w.to_string() }).collect();
        let mut opts: Vec<String> = terms.iter().filter(|t| **t != ans).take(3).cloned().collect();
        if opts.len() < 3 { continue; }
        let pos = (out.len() * 7 + 1) % 4; // deterministic spread of the right answer
        opts.insert(pos, ans.clone());
        used.insert(ans.clone());
        out.push(serde_json::json!({"q": blanked.join(" "), "opts": opts, "a": pos}));
        if out.len() >= max_q { break; }
    }
    out
}

const CSS: &str = "*{box-sizing:border-box}body{margin:0;font:15px/1.5 system-ui,sans-serif;background:#0f1424;color:#dfe6f7}a{color:#7cc4ff;text-decoration:none}a:hover{text-decoration:underline}\
header{padding:14px 20px;background:#151c33;border-bottom:1px solid #26314f;display:flex;gap:16px;align-items:center;flex-wrap:wrap}header h1{font-size:17px;margin:0}\
main{max-width:1200px;margin:0 auto;padding:18px 20px}input[type=search]{background:#0b1020;border:1px solid #2c3a5e;color:#dfe6f7;padding:7px 10px;border-radius:6px;min-width:260px}\
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(260px,1fr));gap:12px}.card{background:#151c33;border:1px solid #26314f;border-radius:8px;padding:12px}.card h3{margin:0 0 4px;font-size:15px}.muted{color:#8a97b8;font-size:13px}\
.cols{display:grid;grid-template-columns:minmax(0,3fr) minmax(0,2fr);gap:16px}@media(max-width:900px){.cols{grid-template-columns:1fr}}\
.panel{background:#151c33;border:1px solid #26314f;border-radius:8px;padding:12px;margin-bottom:14px}.panel h2{font-size:14px;margin:0 0 8px;color:#9fb4e8;text-transform:uppercase;letter-spacing:.04em}\
.seg{padding:2px 0}.seg b{color:#7cc4ff;font-weight:600;margin-right:8px;font-variant-numeric:tabular-nums}.seg.hit{background:#2a3b12}\
.chip{display:inline-block;background:#1d2a4d;border:1px solid #2f4272;border-radius:12px;padding:2px 9px;margin:2px;cursor:pointer;font-size:13px}.chip:hover{background:#294075}\
.slide{display:flex;gap:10px;padding:8px 0;border-top:1px solid #222c49}.slide img{width:150px;height:auto;border-radius:4px;flex:none}.slide pre{margin:0;white-space:pre-wrap;font:12px/1.4 ui-monospace,monospace;color:#c4d0ee}\
.q{margin:10px 0}.opt{display:block;width:100%;text-align:left;margin:4px 0;padding:7px 10px;background:#1a2342;border:1px solid #2c3a5e;color:#dfe6f7;border-radius:6px;cursor:pointer}.opt.good{background:#1d4d2a}.opt.bad{background:#5a2330}";

fn page(title: &str, crumbs: &str, body: &str, script: &str) -> String {
    format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{}</style></head><body><header>{}</header><main>{}</main><script>{}</script></body></html>",
        esc(title), CSS, crumbs, body, script)
}

fn board(course_slug: &str, cname: &str, v: &Video, terms: &[String], quiz: &[serde_json::Value], has_frames: bool) -> String {
    let segs: Vec<serde_json::Value> = v.segments.iter().map(|s| serde_json::json!([s.start, s.text.trim()])).collect();
    let slides: Vec<serde_json::Value> = v.ocr.iter().map(|o| serde_json::json!({"t": o.t, "text": o.text.trim(), "f": o.frame})).collect();
    let data = serde_json::json!({"id": v.id, "segs": segs, "slides": slides, "terms": terms, "quiz": quiz, "frames": has_frames});
    let crumbs = format!("<h1><a href=\"../index.html\">Library</a> / <a href=\"index.html\">{}</a></h1><a href=\"https://www.youtube.com/watch?v={}\" target=\"_blank\" rel=\"noopener\">Watch on YouTube</a>", esc(cname), esc(&v.id));
    let body = format!("<h2 style=\"margin:0 0 4px\">{}</h2><div class=\"muted\">{} · {} segments · {} slides · {} quiz questions</div>\
<div class=\"cols\" style=\"margin-top:14px\"><div>\
<div class=\"panel\"><h2>Key terms (click to search)</h2><div id=\"terms\"></div></div>\
<div class=\"panel\"><h2>Transcript</h2><input id=\"q\" type=\"search\" placeholder=\"Search this lecture\"> <span class=\"muted\" id=\"cnt\"></span><div id=\"tr\" style=\"margin-top:8px\"></div></div></div>\
<div><div class=\"panel\"><h2>Quiz <span class=\"muted\" id=\"score\"></span></h2><div id=\"quiz\"></div></div>\
<div class=\"panel\"><h2>Slide timeline (OCR)</h2><div id=\"slides\"></div></div></div></div>",
        esc(&v.title), fmt_t(v.duration), v.segments.len(), v.ocr.len(), quiz.len());
    let script = format!("const D={};const K='lb:{}:{}';{}", js(&data), esc(course_slug), esc(&v.id), BOARD_JS);
    page(&v.title, &crumbs, &body, &script)
}

const BOARD_JS: &str = r#"
const yt=t=>'https://www.youtube.com/watch?v='+D.id+'&t='+Math.floor(t)+'s';
const f=t=>{t=Math.floor(t);const h=Math.floor(t/3600),m=Math.floor(t%3600/60),s=t%60;return (h?h+':'+String(m).padStart(2,'0'):m)+':'+String(s).padStart(2,'0')};
const $=id=>document.getElementById(id);
function renderTr(q){const el=$('tr');el.textContent='';let n=0;const ql=q.toLowerCase();
 D.segs.forEach(([t,x])=>{const hit=ql&&x.toLowerCase().includes(ql);if(ql&&!hit)return;n++;const d=document.createElement('div');d.className='seg'+(hit?' hit':'');
  const a=document.createElement('a');a.href=yt(t);a.target='_blank';a.rel='noopener';const b=document.createElement('b');b.textContent=f(t);a.appendChild(b);d.appendChild(a);d.appendChild(document.createTextNode(x));el.appendChild(d)});
 $('cnt').textContent=ql?n+' matches':'';}
$('q').addEventListener('input',e=>renderTr(e.target.value));
D.terms.forEach(t=>{const c=document.createElement('span');c.className='chip';c.textContent=t;c.onclick=()=>{$('q').value=t;renderTr(t);$('q').scrollIntoView()};$('terms').appendChild(c)});
D.slides.forEach(s=>{const d=document.createElement('div');d.className='slide';
 if(D.frames&&s.f){const i=document.createElement('img');i.loading='lazy';i.src='frames/'+D.id+'/'+s.f;d.appendChild(i)}
 const w=document.createElement('div');const a=document.createElement('a');a.href=yt(s.t);a.target='_blank';a.rel='noopener';a.textContent=f(s.t);const p=document.createElement('pre');p.textContent=s.text;w.appendChild(a);w.appendChild(p);d.appendChild(w);$('slides').appendChild(d)});
let st=JSON.parse(localStorage.getItem(K)||'{}');
function renderQuiz(){const el=$('quiz');el.textContent='';let ok=0,done=0;
 D.quiz.forEach((q,i)=>{const w=document.createElement('div');w.className='q';const p=document.createElement('div');p.textContent=(i+1)+'. '+q.q;w.appendChild(p);
  q.opts.forEach((o,j)=>{const b=document.createElement('button');b.className='opt';b.textContent=o;const ch=st[i];
   if(ch!==undefined){if(j===q.a)b.classList.add('good');else if(j===ch)b.classList.add('bad')}
   b.onclick=()=>{if(st[i]!==undefined)return;st[i]=j;localStorage.setItem(K,JSON.stringify(st));renderQuiz()};w.appendChild(b)});
  if(st[i]!==undefined){done++;if(st[i]===q.a)ok++}el.appendChild(w)});
 $('score').textContent=D.quiz.length?'('+ok+'/'+done+' correct of '+D.quiz.length+')':'(not enough material)';}
renderTr('');renderQuiz();
"#;

fn read_dir_sorted(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(p).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn build(data: &Path, out: &Path) -> Result<(), String> {
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut lib: Vec<(String, Meta, usize, f64)> = Vec::new();
    let mut lib_search: Vec<serde_json::Value> = Vec::new();
    let (mut n_vid, mut n_words) = (0usize, 0usize);
    for cdir in read_dir_sorted(data).into_iter().filter(|p| p.is_dir()) {
        let cslug = cdir.file_name().unwrap().to_string_lossy().to_string();
        let meta: Meta = fs::read_to_string(cdir.join("meta.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let cname = if !meta.title.is_empty() { meta.title.clone() } else if !meta.course.is_empty() { format!("{} {}", meta.course, meta.term) } else { cslug.clone() };
        let mut vids: Vec<Video> = Vec::new();
        for f in read_dir_sorted(&cdir) {
            if f.extension().map(|e| e == "json").unwrap_or(false) && f.file_name().unwrap() != "meta.json" {
                match fs::read_to_string(&f).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<Video>(&s).map_err(|e| e.to_string())) {
                    Ok(v) => vids.push(v),
                    Err(e) => eprintln!("skip {}: {e}", f.display()),
                }
            }
        }
        if vids.is_empty() { continue; }
        vids.sort_by(|a, b| a.title.cmp(&b.title));
        let terms = key_terms(&vids, 14);
        let cout = out.join(&cslug);
        fs::create_dir_all(&cout).map_err(|e| e.to_string())?;
        let mut rows = String::new();
        let mut total = 0.0;
        for (v, t) in vids.iter().zip(&terms) {
            let has_frames = cdir.join("frames").join(&v.id).is_dir();
            if has_frames {
                let dst = cout.join("frames").join(&v.id);
                fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
                for fr in read_dir_sorted(&cdir.join("frames").join(&v.id)) {
                    if let Some(n) = fr.file_name() { let _ = fs::copy(&fr, dst.join(n)); }
                }
            }
            let quiz = cloze(v, t, 8);
            fs::write(cout.join(format!("{}.html", v.id)), board(&cslug, &cname, v, t, &quiz, has_frames)).map_err(|e| e.to_string())?;
            let wc = v.segments.iter().map(|s| s.text.split_whitespace().count()).sum::<usize>();
            n_words += wc; n_vid += 1; total += v.duration;
            let lec = if v.lecture.is_empty() { &v.title } else { &v.lecture };
            rows.push_str(&format!("<div class=\"card\"><h3><a href=\"{}.html\">{}</a></h3><div class=\"muted\">{} · {} words · {} slides · {} quiz</div><div>{}</div></div>",
                esc(&v.id), esc(lec), fmt_t(v.duration), wc, v.ocr.len(), quiz.len(),
                t.iter().take(6).map(|x| format!("<span class=\"chip\">{}</span>", esc(x))).collect::<String>()));
            lib_search.push(serde_json::json!({"c": cslug, "id": v.id, "t": lec, "k": t.iter().take(8).collect::<Vec<_>>()}));
        }
        let crumbs = format!("<h1><a href=\"../index.html\">Library</a> / {}</h1><span class=\"muted\">{} lectures · {}</span>", esc(&cname), vids.len(), fmt_t(total));
        fs::write(cout.join("index.html"), page(&cname, &crumbs, &format!("<div class=\"grid\">{rows}</div>"), "")).map_err(|e| e.to_string())?;
        lib.push((cslug, Meta { course: meta.course, term: meta.term, title: cname }, vids.len(), total));
    }
    let mut cards = String::new();
    for (s, m, n, d) in &lib {
        cards.push_str(&format!("<div class=\"card\" data-k=\"{}\"><h3><a href=\"{}/index.html\">{}</a></h3><div class=\"muted\">{} lectures · {:.1} h</div></div>", esc(&format!("{} {} {}", m.title, m.course, m.term).to_lowercase()), esc(s), esc(&m.title), n, d / 3600.0));
    }
    let idx = serde_json::Value::Array(lib_search);
    let script = format!("const IDX={};const q=document.getElementById('q'),r=document.getElementById('res');\
function go(){{const t=q.value.toLowerCase().trim();document.querySelectorAll('.card[data-k]').forEach(c=>c.style.display=c.dataset.k.includes(t)?'':'none');r.textContent='';\
if(t.length>1){{IDX.filter(x=>(x.t+' '+x.k.join(' ')).toLowerCase().includes(t)).slice(0,40).forEach(x=>{{const a=document.createElement('a');a.href=x.c+'/'+x.id+'.html';a.textContent=x.t;const d=document.createElement('div');d.appendChild(a);r.appendChild(d)}})}}}}q.addEventListener('input',go)", js(&idx));
    let body = format!("<input id=\"q\" type=\"search\" placeholder=\"Filter courses, lecture titles, key terms\"><div id=\"res\" style=\"margin:10px 0\"></div><div class=\"grid\">{cards}</div>");
    let crumbs = format!("<h1>Course library</h1><span class=\"muted\">{} courses · {} lectures · {} transcript words</span>", lib.len(), n_vid, n_words);
    fs::write(out.join("index.html"), page("Library", &crumbs, &body, &script)).map_err(|e| e.to_string())?;
    println!("built {} courses, {} lectures, {} words -> {}", lib.len(), n_vid, n_words, out.display());
    Ok(())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() == 4 && a[1] == "build" {
        if let Err(e) = build(Path::new(&a[2]), Path::new(&a[3])) { eprintln!("error: {e}"); std::process::exit(1); }
    } else {
        eprintln!("usage: learnboard build <data_dir> <out_dir>");
        std::process::exit(2);
    }
}
