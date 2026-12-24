use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn page() -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<html><body><textarea></textarea></body></html>"));
    rt.set_url("http://example.com/test");
    rt.run_page_init();
    rt
}

#[test]
fn clipboard_and_drag_events_expose_their_data_member() {
    let mut rt = page();
    assert_eq!(
        rt.evaluate(r#"(() => {
 const drag=new DragEvent('drop',{clientX:7,bubbles:true}), legacy=document.createEvent('DragEvent');
 return [new ClipboardEvent('copy').clipboardData,new ClipboardEvent('copy',{clipboardData:null}).clipboardData,
  drag.dataTransfer,drag instanceof MouseEvent,drag.clientX,drag.bubbles,legacy instanceof DragEvent,legacy.dataTransfer];
})()"#).unwrap(),
        json!([null, null, null, true, 7, true, true, null])
    );
}

#[test]
fn clipboard_and_drag_events_reject_other_objects() {
    let mut rt = page();
    assert_eq!(
        rt.evaluate(r#"(() => {
 const error=run=>{try{run();return null}catch(e){return [e.name,e.message]}};
 return [error(()=>new ClipboardEvent('paste',{clipboardData:{}})),error(()=>new DragEvent('drop',{dataTransfer:{}}))];
})()"#).unwrap(),
        json!([
            ["TypeError", "Failed to construct 'ClipboardEvent': Failed to read the 'clipboardData' property from 'ClipboardEventInit': Failed to convert value to 'DataTransfer'."],
            ["TypeError", "Failed to construct 'DragEvent': Failed to read the 'dataTransfer' property from 'DragEventInit': Failed to convert value to 'DataTransfer'."]
        ])
    );
}

#[test]
fn paste_and_drop_handlers_read_the_dispatched_data() {
    let mut rt = page();
    assert_eq!(
        rt.evaluate(r#"(() => {
 // Stands in for the native interface until the engine has one.
 if(typeof DataTransfer==='undefined')globalThis.DataTransfer=class DataTransfer{
  #data=new Map(); setData(type,value){this.#data.set(type,value)} getData(type){return this.#data.get(type)||''}
 };
 const data=new DataTransfer(),box=document.querySelector('textarea'),seen=[];
 data.setData('text/plain','hello');
 box.addEventListener('paste',event=>{event.preventDefault();seen.push(event.clipboardData.getData('text/plain'))});
 box.addEventListener('drop',event=>seen.push(event.dataTransfer===data));
 const allowed=box.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}));
 box.dispatchEvent(new DragEvent('drop',{dataTransfer:data,bubbles:true}));
 return [seen,allowed];
})()"#).unwrap(),
        json!([["hello", true], false])
    );
}
