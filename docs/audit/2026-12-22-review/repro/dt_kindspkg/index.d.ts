export declare function over(x: string): string;
export declare function over(x: number): number;
export declare function gen<T>(x: T): T;
export declare function genNoInfer<T>(): T;
export declare class Foo { n: number; constructor(); get g(): string; m(): number }
export declare enum Color { Red, Green }
export declare const enum CC { A = "a" }
export declare function prom(): Promise<string>;
export declare const ro: readonly number[];
export declare const idx: { [k: string]: number };
export declare function cond<T>(x: T): T extends string ? number : string;
declare const _default: { v: string };
export default _default;
declare global { var __g: string }
export declare const asConst: readonly ["a", 1];
export declare function optArg(a: number, b?: string): number;
export declare function thisDep(this: { n: number }): number;
export declare const holder: { n: number; m(): number };
