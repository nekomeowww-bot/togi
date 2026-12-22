export declare function str(): string;
export declare function num(): number;
export declare function maybe(): string | undefined;
export declare function nul(): string | null;
export declare function anyv(): any;
export declare function unk(): unknown;
export declare function big(): bigint;
export declare const strs: string[];
export declare function takeStrs(xs: string[]): void;
export declare function takeGetter(s: { get(): number }): number;
export declare function cb(f: (x: string) => void): void;
export declare function obj(): { a: number; b?: string };
export interface Opt { n?: number }
export declare function opt(): Opt;
export declare function flip(): string | undefined;
