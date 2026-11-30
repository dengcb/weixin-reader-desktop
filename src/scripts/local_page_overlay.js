(()=>{var log={debug:(...args)=>{const isDev=typeof window!=="undefined"&&window.__TAURI__&&!window.__TAURI__.__currentWindow?.label?.includes("app.");if(isDev){console.log(...args)}},info:(...args)=>{console.log(...args)},warn:(...args)=>{console.warn(...args)},error:(...args)=>{console.error(...args)}};var invoke=(cmd,args)=>{if(window.__TAURI__){return window.__TAURI__.core.invoke(cmd,args)}else{log.warn(`[Tauri] Invoke '${cmd}' failed: API not found`);return Promise.resolve({})}};var listen=(event,handler)=>{if(window.__TAURI__){return window.__TAURI__.event.listen(event,handler)}log.warn(`[Tauri] Listen '${event}' failed: API not found`);return Promise.resolve(()=>{})};var REMOTE_HID_BUTTON_EVENT="remote-hid-button";var subscribeRemoteHidButtons=(handler)=>{let disposed=false;let unlisten=null;listen(REMOTE_HID_BUTTON_EVENT,(event)=>{handler(event.payload)}).then((dispose)=>{if(disposed){dispose();return}unlisten=dispose}).catch((error)=>log.warn("[RemoteHid] 订阅失败",error));return()=>{disposed=true;if(unlisten){unlisten();unlisten=null}}};function showToast(text){const render=()=>{const id="wxrd-toast-container";const host=document.body;if(!host)return;const oldToast=document.getElementById(id);if(oldToast){oldToast.remove()}if(!document.getElementById("wxrd-toast-style")){const style=document.createElement("style");style.id="wxrd-toast-style";style.textContent=`
      @keyframes wxrdToastFadeOut {
        0% { opacity: 0.6; } /* 起始半透明 */
        100% { opacity: 0; }
      }
      .wxrd-toast {
        position: fixed;
        top: 50%;
        left: 50%;
        transform: translate(-50%, -50%);
        font-family: 'Impact', sans-serif;
        font-weight: 400; /* Regular */
        font-size: 200px;
        color: #848484;
        pointer-events: none;
        z-index: 2147483647; /* Max z-index */
        white-space: nowrap;
        user-select: none;
        animation: wxrdToastFadeOut 1s ease-out forwards;
      }
    `;(document.head??document.documentElement).appendChild(style)}const toast=document.createElement("div");toast.id=id;toast.className="wxrd-toast";toast.textContent=text;host.appendChild(toast);toast.addEventListener("animationend",()=>{toast.remove()})};if(document.body){render();return}document.addEventListener("DOMContentLoaded",render,{once:true})}var fetchList=async()=>{const list=await invoke("get_bookstore_list");return Array.isArray(list)?list:[]};listen("show-toast",(event)=>showToast(event.payload));var switchToNext=async()=>{try{const items=await fetchList();if(items.length===0)return;const currentIndex=items.findIndex((item)=>item.current);const currentId=currentIndex>=0?items[currentIndex]?.id??null:null;const nextIndex=currentIndex<0?0:(currentIndex+1)%items.length;const target=items[nextIndex];if(!target||target.id===currentId)return;invoke("switch_bookstore_by_index",{index:target.index}).catch(()=>{return})}catch{}};subscribeRemoteHidButtons((event)=>{if(event.button!=="tv"||event.phase!=="release")return;switchToNext()});})();
