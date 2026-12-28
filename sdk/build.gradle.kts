import org.gradle.api.tasks.compile.JavaCompile

plugins {
    `java-library`
}

sourceSets {
    main {
        java.setSrcDirs(listOf("java"))
        resources.setSrcDirs(emptyList<String>())
    }
}

// Always a full compile. The tree shadows JDK types (java/lang/Math, java/time/**): javac takes a
// type from the sources it is handed, and from the platform's ct.sym otherwise. An incremental
// compile hands it only the changed files, so a changed LocalDate.java is then checked against
// the JDK's ChronoLocalDate rather than this tree's, and fails on methods it never meant to have.
// The whole tree compiles in seconds, so nothing is lost.
tasks.named<JavaCompile>("compileJava") {
    options.isIncremental = false
}

// Firmware and the sim embed one of THESE trees, never compileJava's: build.rs
// picks by the `line-numbers` cargo feature (CARGO_FEATURE_LINE_NUMBERS). Both
// drop everything pico-jvm skips by length (StackMapTable, annotations,
// Signature, …, docs/designs/flash-string-budget-2026-08.md §4);
// `stripClassesLines` keeps LineNumberTable + SourceFile for a JVM that prints
// `(File.java:39)` frames (the sim, debug-profile flash.sh firmware), and
// `stripClasses` drops those too for release firmware, where they would be
// ~15 KB of dead flash. Separate directories so one build's Gradle run can
// never rewrite what another has already include_bytes!'d. Nothing but
// build.rs may consume them — HotSpot rejects frame-less classes.
val stripClasses by tasks.registering(picodroid.ClassStripTask::class) {
    description = "Strip debug attributes from the SDK classes for release firmware embedding"
    inputDir.set(tasks.named<JavaCompile>("compileJava").flatMap { it.destinationDirectory })
    keepLineNumbers.set(false)
    outputDir.set(layout.buildDirectory.dir("classes-stripped/java/main"))
}
val stripClassesLines by tasks.registering(picodroid.ClassStripTask::class) {
    description = "Strip the SDK classes but keep LineNumberTable/SourceFile, for line-numbers firmware"
    inputDir.set(tasks.named<JavaCompile>("compileJava").flatMap { it.destinationDirectory })
    keepLineNumbers.set(true)
    outputDir.set(layout.buildDirectory.dir("classes-stripped-lines/java/main"))
}

// Member-name shrink of the SDK corpus (docs/designs/flash-string-budget-2026-08.md
// §5.2). build.rs invokes one of these — with `-Ppicodroid.shrinkMap=<abs path>`
// — when the firmware is built with PICODROID_SHRINK=1 and the active map has
// `[[member]]` rows, then runs the Rust class-name pass on the output. One
// variant per strip tree above, with distinct output directories so neither
// build can overwrite what the other embedded.
val shrinkMapFile = layout.file(providers.gradleProperty("picodroid.shrinkMap").map { File(it) })
val shrinkMembersStripped by tasks.registering(picodroid.ShrinkMembersTask::class) {
    description = "Apply the shrink map's member renames to the stripped SDK classes"
    inputDir.set(stripClasses.flatMap { it.outputDir })
    mapFile.set(shrinkMapFile)
    outputDir.set(layout.buildDirectory.dir("classes-members-stripped/java/main"))
}
val shrinkMembersStrippedLines by tasks.registering(picodroid.ShrinkMembersTask::class) {
    description = "Apply the shrink map's member renames to the stripped-with-lines SDK classes"
    inputDir.set(stripClassesLines.flatMap { it.outputDir })
    mapFile.set(shrinkMapFile)
    outputDir.set(layout.buildDirectory.dir("classes-members-stripped-lines/java/main"))
}

// The SDK's own java/** references against the contract its apps are held to: the SDK compiles
// against the JDK too, so `new ArrayList<>(collection)` built, and copied nothing on the device
// until 2026-12-27. scripts/pre-commit and CI run it.
tasks.register<picodroid.ApiContractTask>("verifySdkContract") {
    group = "verification"
    description = "Reject java/… references in the SDK that pico-jvm does not serve"
    classesDir.set(tasks.named<JavaCompile>("compileJava").flatMap { it.destinationDirectory })
    contractFile.set(layout.projectDirectory.file("api-contract.tsv"))
    mode.set("error")
    exemptOwners.set(picodroid.classfile.ApiContract.SDK_UNREACHED)
    reportFile.set(layout.buildDirectory.file("reports/sdk-contract.txt"))
}
