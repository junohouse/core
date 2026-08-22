/** The control blocks a pane can pick from.
 *
 *  Each one draws a shape somebody's thumb already knows — a cross, a transport row, a wall of
 *  channel artwork — from the list of commands the thing being driven actually declares. They
 *  are here rather than inside any one class's panel because more than one pane drives the same
 *  shapes: a media player, a navigator and a room all have a d-pad, and the room's forwards to
 *  whichever box it is watching.
 *
 *  Adding one to a pane is an import and a line. That is the whole point of the folder.
 */
export { DPad } from "./DPad";
export { Transport } from "./Transport";
export { Channels } from "./Channels";
