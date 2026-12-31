<div align="center">

<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/docfoo-white.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/docfoo.svg" />
    <img src="assets/docfoo.svg" alt="DocFoo" width="44" align="absmiddle" />
  </picture>
  &nbsp;DocFoo
</h1>

<p><strong>Read the whole paper. Keep the figures. Skip the vector database.</strong></p>

<p>
  <a href="https://github.com/Abhishek19009/docfoo-cli/releases"><img src="https://img.shields.io/badge/Rust-1.88%2B-orange?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.88+" /></a>
  <a href="#how-it-works"><img src="https://img.shields.io/badge/Storage-Single%20SQLite%20File-0ea5e9?style=flat-square&logo=sqlite&logoColor=white" alt="Single SQLite File" /></a>
  <a href="#benchmarks"><img src="https://img.shields.io/badge/Embeddings-Zero%20Vectors-10b981?style=flat-square" alt="Zero Vectors" /></a>
  <a href="#quick-start"><img src="https://img.shields.io/badge/OS-Linux%20%7C%20Windows%20%7C%20macOS-475569?style=flat-square" alt="Platforms" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-22c55e?style=flat-square" alt="MIT License" /></a>
</p>

<p>
  <a href="#why-docfoo">Why DocFoo?</a> &nbsp;·&nbsp;
  <a href="#real-answers-with-figures--tables">Real Answers</a> &nbsp;·&nbsp;
  <a href="#benchmarks">Benchmarks</a> &nbsp;·&nbsp;
  <a href="#quick-start">Quick Start</a> &nbsp;·&nbsp;
  <a href="#cli-reference">CLI Reference</a>
</p>

<br />

<img src="assets/hero.gif" alt="DocFoo terminal demo showing vectorless retrieval with a real cropped FlashAttention figure and exact line citations" width="920" />

</div>

---

## Why DocFoo?

Most RAG tools treat technical documents like plain blog posts. They chop PDFs into arbitrary 500-token chunks, strip out every diagram and table, and ask you to run an embedding model plus a vector database just to search your own folder of papers. The alternative — pointing a multi-turn coding agent at your files — burns several round-trips grepping and reading before it even starts answering.

**DocFoo takes a different path:**

- **Whole sections, never cut-up chunks.** Equations, proofs, and discussions stay intact inside complete Markdown sections with exact `[file:start-end]` line citations.
- **Real figures and tables come back in the answer.** Layout-aware scanning crops every chart, diagram, and table cleanly and links it right beside the prose that explains it.
- **Zero vector databases.** Everything — entities, typed relations, full-text indices, and source sections — lives in a single local SQLite file.
- **Handles vague questions without slowing down technical ones.** Technical queries run locally in milliseconds with zero extra API calls. When you ask a fuzzy or lay question (*"How can the calculation stay exact if the big square array is never kept?"*), a calibrated gate wakes up a lightweight decision model to route you to the right sections in one shot.
- **One writer call.** Retrieval finishes before the LLM ever starts talking — nearly **3x faster** than multi-turn agentic file search, and clean enough that even a local 4B model can write cited answers.

---

## Real Answers, With Figures & Tables

Other RAG pipelines hand you a wall of paraphrased text with broken citations. DocFoo hands you the **actual figures and tables from the paper**, inline, right where they belong.

<table>
  <tr>
    <th width="34%">Typical Chunk / Vector RAG</th>
    <th width="66%">DocFoo Answer (Real Output)</th>
  </tr>
  <tr>
    <td valign="top">
      <p><i>"FlashAttention uses tiling and recomputation in SRAM to reduce memory reads and writes compared to standard attention."</i></p>
      <p>
        ❌ No diagram<br/>
        ❌ No complexity table<br/>
        ❌ Chunk cut off mid-derivation<br/>
        ❌ No exact line numbers to verify
      </p>
    </td>
    <td valign="top">
      <p><strong>FlashAttention</strong> avoids writing the full <em>N × N</em> attention matrix to slow GPU HBM by splitting <em>Q, K, V</em> into blocks that fit inside fast on-chip SRAM and updating the softmax normalization incrementally via <em>online softmax</em> <code>[flash-attention:120-168]</code> <code>[flash-attention:169-214]</code>.</p>
      <p align="center">
        <img src="assets/examples/flash-attention-fig1.jpg" alt="Cropped FlashAttention Figure 1 returned inline by DocFoo" width="94%" />
      </p>
      <p><sub>Actual cropped figure preserved by <code>docfoo scan</code> and returned inline in the answer.</sub></p>
    </td>
  </tr>
</table>

Ask about a table or architecture comparison across multiple papers, and DocFoo preserves those visuals too:

<table>
  <tr>
    <td align="center" width="50%">
      <img src="assets/examples/transformer-table1.jpg" alt="Attention Is All You Need Table 1 cropped by DocFoo" width="96%" />
      <br/><sub><b>Verbatim tables preserved</b> (<i>Attention Is All You Need</i>, Table 1)</sub>
    </td>
    <td align="center" width="50%">
      <img src="assets/examples/longformer-fig4.jpg" alt="Longformer Figure 4 cropped by DocFoo" width="96%" />
      <br/><sub><b>Multi-paper figure comparisons</b> (<i>Longformer</i>, Figure 4)</sub>
    </td>
  </tr>
</table>

---

## How It Works

1. **Scan (`docfoo scan`)** — Runs local layout detection (`PP-DocLayoutV3`) to split PDFs into reading-ordered Markdown, keeping equations sharp and cropping figures and tables with their captions intact.
2. **Index (`docfoo kg --index`)** — Extracts entities, typed relations, and per-section concept summaries into one embedded SQLite file. Edits and deletions sync incrementally by content hash — no full rebuilds.
3. **Retrieve (`docfoo kg --query`)** — Runs fast local BM25 + bounded graph traversal + exact rare-code lookup (for identifiers like `A100-SXM4-40GB`). If lexical hits look weak, a noise-floor gate calls a decision model over section concepts in parallel.
4. **Answer** — Hands complete source sections, cropped assets, and subgraph triples to your chosen model in **one single call**, then expands short citations into exact `[doc:lines]` spans automatically.

---

## Benchmarks

Evaluated on a **50-paper QASPER benchmark** (552 whole sections, 2,001 entities, 3,622 relations, 205 gold-labeled queries) and local scaling tests:

| System | Vector DB? | Scoped R@10 | Scoped nDCG@10 | Unscoped R@10 | Median Latency |
| :--- | :---: | :---: | :---: | :---: | :---: |
| BM25 (Sections) | No | 0.745 | 0.374 | 0.471 | 9.5 ms |
| Dense Bi-Encoder (`bge-small`) | Yes | 0.732 | 0.404 | 0.438 | 43.7 ms |
| Dense Graph-RAG (PPR) | Yes | 0.659 | 0.355 | 0.392 | 108.3 ms |
| **DocFoo** | **No** | **0.752** | **0.409** | **0.529** | **63.7 ms** |

- **2.70x faster end-to-end** than multi-turn agentic file search (`3.11 s` vs. `8.40 s` mean across 12 multi-section QASPER queries on GPT-6-Luna) with higher Token-F1 (`0.295` vs. `0.232`) and gold recall (`0.757` vs. `0.656`).
- **Up to 264x faster incremental updates** when adding or editing a section vs. rebuilding from scratch.
- **~8.3 KiB per section** on disk — a 5,000-section technical library fits in under 40 MB.

---

## Quick Start

### Install

**Linux / macOS:**
```bash
curl -fsSL https://raw.githubusercontent.com/Abhishek19009/docfoo-cli/main/install.sh | bash
```

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/Abhishek19009/docfoo-cli/main/install.ps1 | iex
```

### Scan, Index, and Ask in 60 Seconds

```bash
# 1. Pull native PDF/layout dependencies once
docfoo setup

# 2. Connect your provider (API key or ChatGPT Plus/Pro browser login)
docfoo auth --login openai-codex        # or: docfoo auth --set openrouter

# 3. Pick your scan + answer models
docfoo model --set scan openai-codex/gpt-6.1-sol
docfoo model --set kg openai-codex/gpt-6-luna

# 4. Scan PDFs into clean Markdown + cropped figures
docfoo scan paper.pdf --output papers

# 5. Build the local SQLite knowledge graph
docfoo kg --index --scope papers

# 6. Ask anything — get cited answers with figures & tables
docfoo kg --query "Why doesn't FlashAttention store the N×N matrix?" --scope papers
```

> **Tip:** Want faster scanning without figure cropping? Run `docfoo scan paper.pdf --no-layout --parallel 4`.
> **Multiple accounts?** Use `--profile work` / `--profile personal` (or `DOCFOO_PROFILE`) to keep logins separate while sharing the same library.

---

## CLI Reference

| What you want to do | Command |
| :--- | :--- |
| Check environment & health | `docfoo doctor` |
| List available providers & models | `docfoo providers` / `docfoo models --configured` |
| Scan a PDF or folder of PDFs | `docfoo scan ./pdfs --output papers` |
| Build or incrementally update a graph | `docfoo kg --index --scope papers` |
| Query with cited Markdown output | `docfoo kg --query "..." --scope papers` |
| Machine-readable JSON for scripts/agents | `docfoo kg --query "..." --scope papers --json --quiet` |
| Browse or search your local library | `docfoo resources --list --tree` / `docfoo resources --search "softmax"` |
| Back up or restore everything | `docfoo backup --out backup.zip` / `docfoo restore backup.zip --yes` |

Run `docfoo --help` or `docfoo <command> --help` for full flags. See [docs/CLI.md](docs/CLI.md) for JSON schemas and [docs/HERMES.md](docs/HERMES.md) for Slack/Hermes rendering.

---

## Building From Source

Requires **Rust 1.88+**, **Node.js 24**, and **Bun 1.3.11+**.

```bash
cargo build --release --workspace
cd sidecar && bun install && ./build.sh
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for tests and local release packaging.

---

## License

Released under the [MIT License](LICENSE).
