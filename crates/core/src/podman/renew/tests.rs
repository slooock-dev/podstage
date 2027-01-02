use super::output::Steps;

fn progress(out: &str) -> Vec<String> {
    let mut steps = Steps::default();
    out.lines().filter_map(|line| steps.feed(line)).collect()
}

/// podman's output of a two-stage build whose RUN commands print
/// lines that look like step lines.
#[test]
fn test_progress_of_a_multi_stage_build() {
    podstage_testkit::covers!("F-RUN-05", "F-SET-09");
    let out = "\
[1/2] STEP 1/2: FROM 10ce2859f6a2 AS first
[1/2] STEP 2/2: RUN echo \"STEP 1/1: inside a RUN\" > /f && cat /f
STEP 1/1: inside a RUN
--> Using cache a20419f974aa99ce9457bd7a4654d6f8791bfe8d869ef62b049e5f89efc4dda3
--> a20419f974aa
[2/2] STEP 1/3: FROM 10ce2859f6a2
[2/2] STEP 2/3: COPY --from=first /f /f
--> ebf0723952df
[2/2] STEP 3/3: RUN echo STEP 9/9: output
STEP 9/9: output
[2/2] COMMIT localhost/bp-lines-probe
--> 82c26b6e02ef
Successfully tagged localhost/bp-lines-probe:latest
82c26b6e02ef3356d69c83b5e1c81e13a6f2874aad3ab7bf1830c726e200f7d8
";
    assert_eq!(
        progress(out),
        [
            "[1/2] STEP 1/2: FROM 10ce2859f6a2 AS first",
            "[1/2] STEP 2/2: RUN echo \"STEP 1/1: inside a RUN\" > /f && cat /f",
            "--> Using cache a20419f974aa99ce9457bd7a4654d6f8791bfe8d869ef62b049e5f89efc4dda3",
            "[2/2] STEP 1/3: FROM 10ce2859f6a2",
            "[2/2] STEP 2/3: COPY --from=first /f /f",
            "[2/2] STEP 3/3: RUN echo STEP 9/9: output",
            "[2/2] COMMIT localhost/bp-lines-probe",
        ]
    );
    // A stage prefix alone makes no progress line.
    let none = "\
[1/2] Trying to pull docker.io/library/archlinux:latest...
[x/2] STEP 1/2: FROM x
[1/2]STEP 1/2: FROM x
[1/] STEP 1/2: FROM x
[1/2] COMMIT before any step
";
    assert_eq!(progress(none), Vec::<String>::new());
}
