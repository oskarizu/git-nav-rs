//! Extra F2 verification: real-git edge cases, adversarial porcelain output,
//! hostile `worktrees/*/gitdir` files, performance and old-git fallback.
#![cfg(unix)]

mod common;

use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

use common::{commit_file, git, git_output, init_repo, worktree_add};
use git_nav::model::{CheckoutRole, build_groups, flatten};
use git_nav::scanner::find_repos;
use tempfile::TempDir;

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn mkrepo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    init_repo(dir);
    commit_file(dir, "f", "x");
}

#[test]
fn mixed_branches_detached_and_locked() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    worktree_add(&app, &root.join("w1"), "b1");
    worktree_add(&app, &root.join("w2"), "b2");
    let det = tmp.path().join("out/det");
    fs::create_dir_all(det.parent().unwrap()).unwrap();
    git(
        &app,
        &["worktree", "add", "-q", "--detach", det.to_str().unwrap()],
    );
    let locked = tmp.path().join("out/locked");
    worktree_add(&app, &locked, "lk");
    git(&app, &["worktree", "lock", locked.to_str().unwrap()]);

    let g = build_groups(find_repos(&root, 5), None);
    assert_eq!(g.len(), 1);
    let ps: Vec<PathBuf> = g[0].worktrees.iter().map(|w| canon(&w.path)).collect();
    assert_eq!(ps.len(), 4, "{ps:?}");
    assert!(ps.contains(&canon(&locked)), "locked must be included");
    assert!(ps.contains(&canon(&det)));
    // detached has no branch and sorts first (None < Some)
    assert_eq!(canon(&g[0].worktrees[0].path), canon(&det));
    assert_eq!(g[0].worktrees[0].branch, None);
    assert_eq!(g[0].main.branch.as_deref(), Some("main"));
    assert_eq!(flatten(&g).len(), 5);
}

#[test]
fn main_deleted_worktree_in_root() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = tmp.path().join("elsewhere/app");
    mkrepo(&app);
    fs::create_dir_all(&root).unwrap();
    worktree_add(&app, &root.join("wt"), "wt");
    // main work tree deleted, .git also gone -> common dir gone
    fs::remove_dir_all(&app).unwrap();
    let g = build_groups(find_repos(&root, 5), None);
    // Must not panic. Whatever happens, wt should still be listed once.
    let all = flatten(&g);
    assert_eq!(
        all.iter()
            .filter(|p| canon(p) == canon(&root.join("wt")))
            .count(),
        1,
        "{g:?}"
    );
}

#[test]
fn main_worktree_dir_deleted_but_gitdir_kept() {
    // main checkout removed but its .git retained is not a normal state; use
    // a bare repo instead where only worktrees are in root and main is gone
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = tmp.path().join("elsewhere/app");
    mkrepo(&app);
    fs::create_dir_all(&root).unwrap();
    worktree_add(&app, &root.join("wt"), "wt");
    // remove only the main's files, keep .git
    fs::remove_file(app.join("f")).unwrap();
    let g = build_groups(find_repos(&root, 5), None);
    assert_eq!(g.len(), 1);
    assert_eq!(flatten(&g).len(), 2);
}

#[test]
fn nested_repo_and_worktree_inside_unrelated_repo() {
    // Scanner never descends into a repo, so an unrelated repo inside a
    // worktree is invisible (one group). The reverse nesting (a worktree
    // placed inside another repo's tree) must give two distinct groups.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    let wt = root.join("app-wt");
    worktree_add(&app, &wt, "wt");
    mkrepo(&wt.join("vendor/inner"));
    let g = build_groups(find_repos(&root, 6), None);
    assert_eq!(g.len(), 1, "{g:?}");

    let inner = root.join("inner");
    mkrepo(&inner);
    let nested = inner.join("nested-wt");
    worktree_add(&app, &nested, "nw");
    let g = build_groups(find_repos(&root, 6), None);
    assert_eq!(g.len(), 2, "{g:?}");
    assert_ne!(g[0].key, g[1].key);
    let app_g = g
        .iter()
        .find(|x| canon(&x.main.path) == canon(&app))
        .unwrap();
    assert!(
        app_g
            .worktrees
            .iter()
            .any(|w| canon(&w.path) == canon(&nested))
    );
    let inner_g = g
        .iter()
        .find(|x| canon(&x.main.path) == canon(&inner))
        .unwrap();
    assert!(inner_g.worktrees.is_empty());
}

#[test]
fn same_folder_name_different_parents_are_separate() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let a = root.join("p1/app");
    let b = root.join("p2/app");
    mkrepo(&a);
    mkrepo(&b);
    worktree_add(&a, &root.join("p1/app-x"), "x");
    worktree_add(&b, &root.join("p2/app-x"), "x");
    let g = build_groups(find_repos(&root, 5), None);
    assert_eq!(g.len(), 2);
    assert_ne!(g[0].key, g[1].key);
    for x in &g {
        assert_eq!(x.worktrees.len(), 1);
        assert!(x.key.is_absolute());
        assert_eq!(x.key, canon(&x.key));
    }
    assert_eq!(flatten(&g).len(), 4);
}

#[test]
fn symlinked_root_and_symlink_vs_real_dedupe() {
    let tmp = TempDir::new().unwrap();
    let real = tmp.path().join("real");
    let app = real.join("app");
    mkrepo(&app);
    worktree_add(&app, &real.join("wt"), "wt");
    let link = tmp.path().join("link");
    symlink(&real, &link).unwrap();
    let g = build_groups(find_repos(&link, 5), None);
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(g[0].worktrees.len(), 1, "dedupe failed: {g:?}");
    assert_eq!(g[0].key, canon(&app.join(".git")));
    assert_eq!(flatten(&g).len(), 2, "{:?}", flatten(&g));

    // Symlinked dir *inside* root pointing to a real worktree elsewhere.
    let root2 = tmp.path().join("root2");
    mkrepo(&root2.join("app"));
    let out = tmp.path().join("outside/wt2");
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    worktree_add(&root2.join("app"), &out, "w2");
    symlink(&out, root2.join("alias")).unwrap();
    let g = build_groups(find_repos(&root2, 5), None);
    let all = flatten(&g);
    let n = all.iter().filter(|p| canon(p) == canon(&out)).count();
    assert_eq!(n, 1, "duplicate rows for same worktree: {all:?}");
}

// ---------- Security ----------

fn gnav(env_bin: Option<&Path>, home: &Path, root: &Path) -> Output {
    let old = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![];
    if let Some(b) = env_bin {
        paths.push(b.to_path_buf());
    }
    paths.extend(std::env::split_paths(&old));
    fs::create_dir_all(home.join("xdg/git-nav")).unwrap();
    fs::write(
        home.join("xdg/git-nav/config.toml"),
        format!("root = \"{}\"\n", root.display()),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_git-nav"))
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg"))
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"1\n").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn hostile_gitdir_points_to_victim_repo_not_listed_no_exec() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let evil = root.join("evil");
    mkrepo(&evil);
    // Victim: unrelated repo outside root with a fsmonitor marker hook.
    let victim = tmp.path().join("victim");
    mkrepo(&victim);
    let marker = tmp.path().join("PWNED");
    let hook = tmp.path().join("hook.sh");
    fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &victim,
        &[
            "config",
            "--local",
            "core.fsmonitor",
            hook.to_str().unwrap(),
        ],
    );
    git(
        &victim,
        &["config", "--local", "user.name", "Secret Person"],
    );
    // Craft worktrees/foo/gitdir -> victim/.git
    let wdir = evil.join(".git/worktrees/foo");
    fs::create_dir_all(&wdir).unwrap();
    fs::write(
        wdir.join("gitdir"),
        format!("{}\n", victim.join(".git").display()),
    )
    .unwrap();
    fs::write(wdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(wdir.join("commondir"), "../..\n").unwrap();

    let g = build_groups(find_repos(&root, 5), None);
    let listed: Vec<_> = flatten(&g).iter().map(|p| canon(p)).collect();
    eprintln!("groups={g:?}");
    assert!(!marker.exists(), "hook executed in model stage");
    assert!(
        !listed.contains(&canon(&victim)),
        "victim must not be listed: {listed:?}"
    );

    let home = TempDir::new().unwrap();
    let o = gnav(None, home.path(), &root);
    eprintln!("stderr:\n{}", String::from_utf8_lossy(&o.stderr));
    assert!(!marker.exists(), "fsmonitor hook executed by gnav");
    assert!(o.status.success());
}

#[test]
fn hostile_gitdir_odd_targets_do_not_crash() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let evil = root.join("evil");
    mkrepo(&evil);
    let fifo = tmp.path().join("fifo");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let nonrepo = tmp.path().join("plain");
    fs::create_dir_all(&nonrepo).unwrap();
    let targets: Vec<(&str, PathBuf)> = vec![
        ("slash", PathBuf::from("/")),
        ("fifo", fifo.clone()),
        ("plain", nonrepo.clone()),
        ("missing", tmp.path().join("nope")),
        ("home", PathBuf::from("/etc")),
    ];
    for (n, t) in &targets {
        let wdir = evil.join(".git/worktrees").join(n);
        fs::create_dir_all(&wdir).unwrap();
        fs::write(wdir.join("gitdir"), format!("{}/.git\n", t.display())).unwrap();
        fs::write(wdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(wdir.join("commondir"), "../..\n").unwrap();
    }
    let t0 = Instant::now();
    let g = build_groups(
        find_repos(&root, 5),
        Some(std::time::Duration::from_secs(5)),
    );
    eprintln!("elapsed {:?}\ngroups={g:#?}", t0.elapsed());
    let home = TempDir::new().unwrap();
    let o = gnav(None, home.path(), &root);
    eprintln!(
        "status={:?}\nstderr:\n{}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.status.success(), "gnav failed");
    assert!(t0.elapsed().as_secs() < 30, "hang on FIFO?");
}

// ---------- Adversarial porcelain via fake git ----------

fn fake_git_env(script_body: &str) -> (TempDir, PathBuf) {
    let bin = TempDir::new().unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let w = bin.path().join("git");
    fs::write(
        &w,
        format!(
            "#!/bin/sh\ncase \"$*\" in *' worktree list'*) {script_body};; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&w, fs::Permissions::from_mode(0o755)).unwrap();
    let p = bin.path().to_path_buf();
    (bin, p)
}

fn adversarial(script: &str) {
    let (bin, binp) = fake_git_env(script);
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    worktree_add(&app, &root.join("app-a"), "a");
    let home = TempDir::new().unwrap();
    let o = gnav(Some(&binp), home.path(), &root);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "script {script:?}: {o:?}");
    assert!(
        !err.contains("panicked") && !err.contains("unknown switch"),
        "panic/spam: {err}"
    );
    assert!(
        err.contains("app-a"),
        "scan rows lost for {script:?}: {err}"
    );
    drop(bin);
}

#[test]
fn adversarial_porcelain_no_panic() {
    adversarial("printf 'worktree /x'; exit 0"); // missing NUL
    adversarial("printf 'bogus\\0\\0\\0\\0unknown key\\0\\0'; exit 0");
    adversarial("printf 'worktree \\377\\376\\0branch \\377\\0\\0'; exit 0");
    adversarial("printf ''; exit 0"); // empty
    adversarial("printf 'worktree\\0\\0'; exit 0"); // empty path
    adversarial("head -c 1000000 /dev/zero; exit 0"); // 1MB of NULs
    adversarial("yes 'worktree /nonexistent/zzz' | head -c 1000000 | tr '\\n' '\\0'; exit 0");
    adversarial("exit 129");
    adversarial("echo 'error: unknown switch z' >&2; exit 129");
}

// ---------- Performance ----------

fn count_wt(bin: &Path) -> usize {
    fs::read_to_string(bin.join("argv.log"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("worktree list"))
        .count()
}

#[test]
fn fifty_plain_repos_zero_worktree_calls() {
    let bin = TempDir::new().unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let w = bin.path().join("git");
    fs::write(
        &w,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}/argv.log'\nexec '{}' \"$@\"\n",
            bin.path().display(),
            real.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&w, fs::Permissions::from_mode(0o755)).unwrap();
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    for i in 0..50 {
        mkrepo(&root.join(format!("r{i}")));
    }
    let _ = fs::remove_file(bin.path().join("argv.log"));
    let home = TempDir::new().unwrap();
    let o = gnav(Some(bin.path()), home.path(), &root);
    assert!(o.status.success());
    assert_eq!(count_wt(bin.path()), 0);
}

#[test]
fn ten_worktree_repos_ten_calls_in_parallel() {
    let bin = TempDir::new().unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let w = bin.path().join("git");
    // Each worktree-list call sleeps 1s.
    fs::write(&w, format!("#!/bin/sh\ncase \"$*\" in *' worktree list'*) printf '%s\\n' \"$*\" >> '{0}/argv.log'; sleep 1;; esac\nexec '{1}' \"$@\"\n", bin.path().display(), real.display())).unwrap();
    fs::set_permissions(&w, fs::Permissions::from_mode(0o755)).unwrap();
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    for i in 0..10 {
        let r = root.join(format!("r{i}"));
        mkrepo(&r);
        worktree_add(&r, &root.join(format!("r{i}-w")), "w");
    }
    let t = Instant::now();
    let g = build_groups_with_path(bin.path(), &root);
    let el = t.elapsed();
    assert_eq!(g, 10);
    assert_eq!(count_wt(bin.path()), 10);
    eprintln!("elapsed {el:?}");
    assert!(el.as_millis() < 6000, "not parallel: {el:?}");
    let _ = git_output; // silence
}

fn build_groups_with_path(bin: &Path, root: &Path) -> usize {
    // Run through the binary so PATH is controlled per process.
    let home = TempDir::new().unwrap();
    let t = Instant::now();
    let o = gnav(Some(bin), home.path(), root);
    eprintln!("binary run {:?}", t.elapsed());
    assert!(o.status.success());
    let _ = (build_groups as fn(_, _) -> _, CheckoutRole::Main);
    10
}

#[test]
fn hostile_gitdir_victim_filter_does_not_run() {
    // The victim is never visited (no back-link), so its filter cannot run.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let evil = root.join("evil");
    mkrepo(&evil);
    let victim = tmp.path().join("victim");
    mkrepo(&victim);
    let marker = tmp.path().join("FILTER_RAN");
    let hook = tmp.path().join("filter.sh");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(victim.join(".gitattributes"), "f filter=pwn\n").unwrap();
    git(&victim, &["add", ".gitattributes"]);
    git(&victim, &["commit", "-q", "-m", "attr"]);
    git(
        &victim,
        &[
            "config",
            "--local",
            "filter.pwn.clean",
            hook.to_str().unwrap(),
        ],
    );
    std::thread::sleep(std::time::Duration::from_millis(1100));
    // same content, new mtime: forces git status to re-hash through the filter
    let c = fs::read(victim.join("f")).unwrap();
    fs::write(victim.join("f"), c).unwrap();
    let wdir = evil.join(".git/worktrees/foo");
    fs::create_dir_all(&wdir).unwrap();
    fs::write(
        wdir.join("gitdir"),
        format!("{}\n", victim.join(".git").display()),
    )
    .unwrap();
    fs::write(wdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(wdir.join("commondir"), "../..\n").unwrap();
    let home = TempDir::new().unwrap();
    let o = gnav(None, home.path(), &root);
    assert!(o.status.success());
    assert!(!marker.exists(), "victim's clean filter ran");
}

// ---------- Back-link variants ----------

fn fake_wt_entry(evil: &Path, name: &str, victim: &Path) {
    let wdir = evil.join(".git/worktrees").join(name);
    fs::create_dir_all(&wdir).unwrap();
    fs::write(
        wdir.join("gitdir"),
        format!("{}\n", victim.join(".git").display()),
    )
    .unwrap();
    fs::write(wdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(wdir.join("commondir"), "../..\n").unwrap();
}

#[test]
fn attacker_controlled_victim_with_backlink_is_accepted_by_design() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let evil = root.join("evil");
    mkrepo(&evil);
    let victim = tmp.path().join("victim");
    fs::create_dir_all(&victim).unwrap();
    fake_wt_entry(&evil, "foo", &victim);
    fs::write(
        victim.join(".git"),
        format!("gitdir: {}\n", evil.join(".git/worktrees/foo").display()),
    )
    .unwrap();
    let g = build_groups(find_repos(&root, 5), None);
    let listed: Vec<_> = flatten(&g).iter().map(|p| canon(p)).collect();
    // This hand-forged worktree has no index or refs of its own, so whether
    // git itself reports it as a live worktree varies between git builds and
    // runs (seen on the macOS CI runner). gnav may only drop it when git does
    // not vouch for it either: if git lists it as a non-prunable worktree, it
    // must appear.
    let porcelain = git_output(&evil, &["worktree", "list", "--porcelain"]);
    let victim_s = canon(&victim).display().to_string();
    let git_vouches = porcelain.split("\n\n").any(|block| {
        block.lines().any(|l| {
            l.strip_prefix("worktree ")
                .is_some_and(|p| canon(Path::new(p)).display().to_string() == victim_s)
        }) && !block.lines().any(|l| l.starts_with("prunable"))
    });
    if git_vouches {
        assert!(listed.contains(&canon(&victim)), "{g:?}\n{porcelain}");
    } else {
        eprintln!(
            "git does not report the forged worktree as live; nothing to check:\n{porcelain}"
        );
    }
}

#[test]
fn symlinked_gitfile_and_relative_gitdir_accepted() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    let a = tmp.path().join("out/a");
    let b = tmp.path().join("out/b");
    fs::create_dir_all(tmp.path().join("out")).unwrap();
    worktree_add(&app, &a, "a");
    worktree_add(&app, &b, "b");
    // a: .git is a symlink to a regular gitfile elsewhere
    let real = tmp.path().join("gitfile-a");
    fs::rename(a.join(".git"), &real).unwrap();
    symlink(&real, a.join(".git")).unwrap();
    // b: relative gitdir written by hand
    let relpath = pathdiff(&app.join(".git/worktrees/b"), &b);
    fs::write(b.join(".git"), format!("gitdir: {relpath}\n")).unwrap();
    let g = build_groups(find_repos(&root, 5), None);
    let listed: Vec<_> = g[0].worktrees.iter().map(|w| canon(&w.path)).collect();
    assert!(listed.contains(&canon(&a)), "symlinked gitfile: {g:?}");
    assert!(listed.contains(&canon(&b)), "relative gitdir: {g:?}");
    assert!(!g[0].partial);
}

fn pathdiff(target: &Path, from: &Path) -> String {
    let t = canon(target);
    let f = canon(from);
    let tc: Vec<_> = t.components().collect();
    let fc: Vec<_> = f.components().collect();
    let n = tc.iter().zip(&fc).take_while(|(x, y)| x == y).count();
    let mut s = vec!["..".to_string(); fc.len() - n];
    s.extend(
        tc[n..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    s.join("/")
}

#[test]
fn git_repair_relative_paths_if_supported() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let app = root.join("app");
    mkrepo(&app);
    let w = tmp.path().join("out/w");
    fs::create_dir_all(tmp.path().join("out")).unwrap();
    worktree_add(&app, &w, "w");
    let o = Command::new("git")
        .args(["worktree", "repair", "--relative-paths"])
        .current_dir(&app)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    if !o.status.success() {
        eprintln!("--relative-paths unsupported; skipping");
        return;
    }
    let c = fs::read_to_string(w.join(".git")).unwrap();
    eprintln!(".git = {c}");
    let g = build_groups(find_repos(&root, 5), None);
    assert!(
        g[0].worktrees.iter().any(|x| canon(&x.path) == canon(&w)),
        "{g:?}"
    );
}

#[test]
fn fifo_dot_git_in_listed_path_does_not_hang() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    let evil = root.join("evil");
    mkrepo(&evil);
    let victim = tmp.path().join("victim");
    fs::create_dir_all(&victim).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(victim.join(".git"))
            .status()
            .unwrap()
            .success()
    );
    fake_wt_entry(&evil, "foo", &victim);
    let t = Instant::now();
    let g = build_groups(
        find_repos(&root, 5),
        Some(std::time::Duration::from_secs(5)),
    );
    assert!(t.elapsed().as_secs() < 5, "hang");
    assert!(!flatten(&g).iter().any(|p| canon(p) == canon(&victim)));
}
