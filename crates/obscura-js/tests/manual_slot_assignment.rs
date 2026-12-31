use obscura_dom::parse_html;
use obscura_js::runtime::ObscuraJsRuntime;

#[test]
fn manual_slot_assignment_assign_reassign_flatten_and_type_checks() {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html(
        "<!doctype html><html><body>\
         <div id='host'><span id='a'>A</span><em id='b'>B</em></div>\
         <div id='closed-host'><span id='c'>C</span></div>\
         </body></html>",
    ));
    rt.run_page_init();
    let out = rt
        .evaluate(
            r#"(() => {
                const host = document.getElementById('host');
                const root = host.attachShadow({ mode: 'open', slotAssignment: 'manual' });
                const slotA = document.createElement('slot');
                const fallback = document.createElement('i');
                fallback.textContent = 'fallback';
                slotA.appendChild(fallback);
                const slotB = document.createElement('slot');
                root.appendChild(slotA);
                root.appendChild(slotB);

                const a = document.getElementById('a');
                const b = document.getElementById('b');
                const beforeCount = slotA.assignedNodes().length;
                const beforeFlat = slotA.assignedNodes({ flatten: true }).map(n => n.tagName);
                const beforeSlot = a.assignedSlot;

                slotA.assign(a, b, a);
                const afterAssignIds = slotA.assignedElements().map(el => el.id);
                const aSlotMatch = a.assignedSlot === slotA;
                const bSlotMatch = b.assignedSlot === slotA;

                slotB.assign(b);
                const afterMoveA = slotA.assignedElements().map(el => el.id);
                const afterMoveB = slotB.assignedElements().map(el => el.id);
                const bMovedMatch = b.assignedSlot === slotB;

                slotA.assign();
                const afterClearA = slotA.assignedNodes().length;
                const aAfterClear = a.assignedSlot;

                let invalidThrew = false;
                try { slotA.assign(123); } catch (e) { invalidThrew = e instanceof TypeError; }
                let commentThrew = false;
                try { slotA.assign(document.createComment('x')); } catch (e) { commentThrew = e instanceof TypeError; }

                const closedHost = document.getElementById('closed-host');
                const closedRoot = closedHost.attachShadow({ mode: 'closed', slotAssignment: 'manual' });
                const closedSlot = document.createElement('slot');
                closedRoot.appendChild(closedSlot);
                const c = document.getElementById('c');
                closedSlot.assign(c);
                const closedAssigned = closedSlot.assignedElements().map(el => el.id);
                const closedAssignedSlotHidden = c.assignedSlot === null;

                return {
                    beforeCount,
                    beforeFlat,
                    beforeSlotIsNull: beforeSlot === null,
                    afterAssignIds,
                    aSlotMatch,
                    bSlotMatch,
                    afterMoveA,
                    afterMoveB,
                    bMovedMatch,
                    afterClearA,
                    aAfterClearIsNull: aAfterClear === null,
                    invalidThrew,
                    commentThrew,
                    closedAssigned,
                    closedAssignedSlotHidden,
                };
            })()"#,
        )
        .expect("evaluate manual slot assignment");

    assert_eq!(out["beforeCount"], 0);
    assert_eq!(out["beforeFlat"], serde_json::json!(["I"]));
    assert_eq!(out["beforeSlotIsNull"], true);
    assert_eq!(out["afterAssignIds"], serde_json::json!(["a", "b"]));
    assert_eq!(out["aSlotMatch"], true);
    assert_eq!(out["bSlotMatch"], true);
    assert_eq!(out["afterMoveA"], serde_json::json!(["a"]));
    assert_eq!(out["afterMoveB"], serde_json::json!(["b"]));
    assert_eq!(out["bMovedMatch"], true);
    assert_eq!(out["afterClearA"], 0);
    assert_eq!(out["aAfterClearIsNull"], true);
    assert_eq!(out["invalidThrew"], true);
    assert_eq!(out["commentThrew"], true);
    assert_eq!(out["closedAssigned"], serde_json::json!(["c"]));
    assert_eq!(out["closedAssignedSlotHidden"], true);
}
