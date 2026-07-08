// Global types for window-assigned properties used across frontend JS files.
// Deno resolves JSDoc @typedef from .js files via /// <reference path>,
// making this the single source of cross-file types.

/** @typedef {{id:string, name:string}} Model */

/** @typedef {{
 *  models: Array<Model>,
 *  activePath: Array<string>,
 *  messageById: Record<string,Message>,
 *  childrenByParent: Map<string, Array<Message>>,
 *  sidebarVisible: {value:boolean},
 *  isSending: {value:boolean},
 *  isFetchingConversation: {value:boolean}
 * }} State */

/** @typedef {{
 *  id: string,
 *  role: string,
 *  content: string,
 *  variant: number,
 *  parent_id: string|null
 * }} Message */

/** @typedef {{port:number}} JDConfig */

/**
 * @typedef {typeof globalThis & {
 *   state: State,
 *   api: (path:string)=>string,
 *   showConversation: (conversationId:string, modelId:string)=>Promise<void>,
 *   sendMessage: (text:string)=>Promise<void>,
 *   deleteMessage: (messageId:string)=>Promise<void>,
 *   editMessage: (messageId:string)=>void,
 *   toggleSidebar: ()=>void,
 *   fetchConversations: ()=>Promise<void>,
 *   setOnConversationSelected: (fn:((id:string,model:string)=>void)|null)=>void,
 *   showError: (messageId:string, text:string, retryFn?:()=>void)=>void,
 *   hideError: (messageId:string)=>void,
 *   countBranches: (msgId:string)=>number,
 *   clearMessages: ()=>void,
 *   appendError: (text:string)=>void,
 *   appendMessage: (role:string, text:string, messageId:string, variant:number, depth?:number, onPath?:boolean)=>string,
 *   buildTree: ()=>void,
 *   renderTree: ()=>void,
 *   isOnActivePath: (msgId:string)=>boolean,
 *   branchMessage: (messageId:string)=>Promise<void>,
 *   forkConversation: (messageId:string)=>Promise<void>,
 *   navigateBranch: (messageId:string, direction:number)=>void,
 *   loadUserBackground: ()=>void,
 *   saveUserBackground: (url:string)=>void,
 *   escapeHtml: (str:string)=>string,
 *   createNewConversation: ()=>Promise<void>,
 *   __JD_CONFIG__: JDConfig
 * }} JDWindow */
