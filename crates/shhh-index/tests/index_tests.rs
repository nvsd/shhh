use std::time::Instant;
use shhh_core::{AccountId, Channel, MessageId, ThreadId};
use shhh_index::{
    HybridIndex, IndexedDoc, MiniPalette, PaletteItem, PaletteKind, ProvenanceDoc, SalienceHeap,
    SearchFilter, SpanOrigin, rrf_fuse,
};

fn doc(seq: u32, channel: Channel, sender: &str, from_me: bool) -> IndexedDoc {
    IndexedDoc {
        seq,
        message_id: MessageId(format!("acct/m{seq}")),
        thread_id: ThreadId(format!("acct/t{}", seq % 10)),
        account_id: AccountId(format!("{}:me", channel.key())),
        channel,
        sender_name: sender.to_owned(),
        from_me,
        sent_at: 1_700_000_000 + seq as u64,
    }
}

#[test]
fn hybrid_vector_search_and_roaring_filters() {
    let mut idx = HybridIndex::with_default_embedder();
    idx.upsert(doc(1, Channel::Email, "Sarah", false), "Let's grab tacos at Veracruz All Natural next Friday");
    idx.upsert(doc(2, Channel::Discord, "Alex", false), "The Cloudflare R2 bucket invoice is attached");
    idx.upsert(doc(3, Channel::GoogleFi, "Mom", false), "Gate code for the apartment is 4829#");
    idx.upsert(doc(4, Channel::Email, "Billing", false), "Your monthly Stripe invoice #9012 is ready");

    // Typo-tolerant semantic/n-gram lookup across all channels
    let hits = idx.search_vectors("veracruzz taco sarah", &SearchFilter::default(), 3);
    assert!(!hits.is_empty());
    assert_eq!(hits[0].1.seq, 1);

    // RoaringBitmap channel filter isolates Discord invoice from Email invoice
    let discord_only = SearchFilter { channel: Some(Channel::Discord), ..Default::default() };
    let filtered = idx.search_vectors("invoice", &discord_only, 5);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].1.seq, 2);

    // Swap-remove deletes cleanly with zero tombstones
    idx.remove(1);
    assert_eq!(idx.len(), 3);
    let after = idx.search_vectors("veracruz tacos", &SearchFilter::default(), 3);
    assert!(after.iter().all(|(_, d)| d.seq != 1));
}

#[test]
fn rrf_fuses_fts_and_vector_rankings() {
    let fts = vec!["m1", "m2", "m3"];
    let vec_hits = vec!["m3", "m1", "m4"];
    let fused = rrf_fuse(&[(&fts, 1.0), (&vec_hits, 1.0)], 60.0, 4);
    assert_eq!(fused[0].id, "m1");
    assert_eq!(fused[0].sources, 0b11); // present in both FTS and vector lists
    assert_eq!(fused[1].id, "m3");
    assert_eq!(fused[1].sources, 0b11);
}

#[test]
fn mini_palette_fuzzy_commands_and_people() {
    let mut pal = MiniPalette::new();
    pal.set_items(vec![
        PaletteItem { id: "cmd:sum".into(), kind: PaletteKind::Command, label: "summarize".into(), subtitle: "Amber summary of thread".into() },
        PaletteItem { id: "cmd:draft".into(), kind: PaletteKind::Command, label: "draft".into(), subtitle: "Write amber reply".into() },
        PaletteItem { id: "p:sarah".into(), kind: PaletteKind::Person, label: "Sarah Chen".into(), subtitle: "Gmail · Discord · Fi".into() },
        PaletteItem { id: "p:alex".into(), kind: PaletteKind::Person, label: "Alex Rivera".into(), subtitle: "Discord".into() },
    ]);

    let cmd_hits = pal.query("/smrz", 5);
    assert_eq!(cmd_hits.len(), 1);
    assert_eq!(cmd_hits[0].id, "cmd:sum");

    let person_hits = pal.query("@srh", 5);
    assert_eq!(person_hits.len(), 1);
    assert_eq!(person_hits[0].id, "p:sarah");
}

#[test]
fn salience_heap_decays_lazily_and_ranks() {
    let mut heap = SalienceHeap::with_half_life(600.0); // 10 min half-life
    heap.bump(ThreadId("old".into()), 10.0, 1000);
    heap.bump(ThreadId("fresh".into()), 6.0, 2200); // 20 min later: old decayed to 2.5

    let top = heap.top(2200, 1.0, 5);
    assert_eq!(top[0].0, ThreadId("fresh".into()));
    assert_eq!(top[1].0, ThreadId("old".into()));
    assert!((top[1].1 - 2.5).abs() < 0.05);
}

#[test]
fn provenance_doc_fades_edited_amber_slices() {
    let mut doc = ProvenanceDoc::from_ai("Sounds good, see you at 7pm!");
    assert!((doc.ai_ratio() - 1.0).abs() < 1e-6);

    // Human edits "7pm" -> "8:30pm"
    let start = doc.plain_text().find("7pm").unwrap();
    doc.apply_human_edit(start, start + 3, "8:30pm");
    assert_eq!(doc.plain_text(), "Sounds good, see you at 8:30pm!");
    assert_eq!(doc.spans.len(), 3);
    assert_eq!(doc.spans[0].origin, SpanOrigin::AiDraft);
    assert_eq!(doc.spans[1].origin, SpanOrigin::Human);
    assert_eq!(doc.spans[1].text, "8:30pm");
    assert_eq!(doc.spans[2].origin, SpanOrigin::AiDraft);
    assert!(doc.ai_ratio() < 0.85 && doc.ai_ratio() > 0.70);
}

#[test]
fn simd_vector_slab_speed_50k_messages() {
    let mut idx = HybridIndex::with_default_embedder();
    for seq in 1..=50_000_u32 {
        let ch = match seq % 4 {
            0 => Channel::Email,
            1 => Channel::Discord,
            2 => Channel::GoogleFi,
            _ => Channel::Ai,
        };
        let text = if seq == 42_123 {
            "dentist appointment confirmed for Thursday 3pm with Dr. Patel"
        } else {
            "regular chat message about dinner plans and weekend coffee"
        };
        idx.upsert(doc(seq, ch, "Friend", false), text);
    }

    let t0 = Instant::now();
    let hits = idx.search_vectors("dentist appointment patel thursday", &SearchFilter::default(), 10);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(hits[0].1.seq, 42_123);
    eprintln!("50k-message two-stage 1-bit + simsimd i8 scan: {elapsed_ms:.2} ms");
}
