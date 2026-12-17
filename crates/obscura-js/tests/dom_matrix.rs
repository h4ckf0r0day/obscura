use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn check(script: &str) {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html(
        "<!doctype html><title>DOMMatrix</title>",
    ));
    runtime.run_page_init();
    let caught = format!("(() => {{ try {{ return {script}; }} catch (error) {{ return String(error.stack); }} }})()");
    assert_eq!(runtime.evaluate(&caught).unwrap(), json!(true));
}

#[test]
fn mutable_transforms_return_the_receiver_and_use_the_correct_multiplication_order() {
    check(
        r#"(() => {
        const methods = [
            'multiplySelf', 'preMultiplySelf', 'translateSelf', 'scaleSelf', 'scale3dSelf',
            'rotateSelf', 'rotateAxisAngleSelf', 'rotateFromVectorSelf', 'skewXSelf', 'skewYSelf',
            'invertSelf', 'setMatrixValue',
        ];
        for (const name of methods) {
            if (typeof DOMMatrix.prototype[name] !== 'function') throw Error('Missing ' + name);
            const matrix = new DOMMatrix();
            const args = name === 'setMatrixValue' ? ['none'] : [];
            if (matrix[name](...args) !== matrix || !matrix.isIdentity || !matrix.is2D) {
                throw Error(name + ' should preserve and return the identity with defaults');
            }
        }

        const values = m => [m.a, m.b, m.c, m.d, m.e, m.f].join(',');
        const matrix = new DOMMatrix();
        const result = matrix.translateSelf(10, 20).scaleSelf(2).translateSelf(-10, -20);
        if (result !== matrix || values(matrix) !== '2,0,0,2,-10,-20') throw Error('Chain');

        const scale = DOMMatrix.fromMatrix({a: 2, m11: 2, d: 3});
        const post = new DOMMatrix([1, 0, 0, 1, 4, 5]).multiplySelf(scale);
        const pre = new DOMMatrix([1, 0, 0, 1, 4, 5]).preMultiplySelf(scale);
        if (values(post) !== '2,0,0,3,4,5' || values(pre) !== '2,0,0,3,8,15') {
            throw Error('Multiply order');
        }

        const original = new DOMMatrix([2, 0, 0, 3, 4, 5]);
        for (const immutable of [
            original.multiply({a: 2, d: 2}), original.inverse(), original.translate(1, 2),
            original.scale(2), original.rotate(180),
        ]) {
            if (immutable === original || immutable.isIdentity || !immutable.is2D) {
                throw Error('Immutable transform result');
            }
        }
        if (original.scale(2).a !== 4 || values(original) !== '2,0,0,3,4,5') {
            throw Error('Immutable transform mutated the receiver');
        }
        const serialized = JSON.parse(JSON.stringify(original));
        if (serialized.e !== 4 || serialized.m41 !== 4 || !serialized.is2D) {
            throw Error('JSON must retain matrix coefficients');
        }
        const clone = structuredClone([original, original]);
        if (clone[0] !== clone[1] || clone[0] === original || !(clone[0] instanceof DOMMatrix) ||
            values(clone[0]) !== values(original)) throw Error('Structured clone');
        const taggedObject = {[Symbol.toStringTag]: 'DOMMatrix', e: 9};
        if (structuredClone(taggedObject).e !== 9) throw Error('A tag cannot spoof the matrix brand');
        return true;
    })()"#,
    );
}

#[test]
fn mutable_transforms_track_depth_and_apply_origins_and_angles() {
    check(
        r#"(() => {
        function point(m, input, expected) {
            const p = m.transformPoint(input);
            if ([p.x, p.y, p.z, p.w].some((v, i) => !(Math.abs(v - expected[i]) < 1e-10))) {
                throw Error('Unexpected point ' + JSON.stringify(p));
            }
        }
        const identity3d = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
        const constructed = new DOMMatrix(identity3d);
        if (constructed.is2D || !constructed.isIdentity || new DOMMatrix(constructed).is2D ||
            DOMMatrix.fromFloat64Array(new Float64Array(identity3d)).is2D ||
            !DOMMatrix.fromFloat32Array(new Float32Array([1, 0, 0, 1, 0, 0])).is2D) {
            throw Error('Sequence dimensionality');
        }

        const moved = new DOMMatrix().translateSelf(1, 2, 3);
        if (moved.is2D || moved.m43 !== 3 || !moved.translateSelf(-1, -2, -3).isIdentity || moved.is2D) {
            throw Error('Translation must keep its 3D state');
        }
        const flagged = new DOMMatrix().multiplySelf({is2D: false});
        if (flagged.is2D || !flagged.isIdentity || new DOMMatrix().preMultiplySelf(flagged).is2D) {
            throw Error('Multiply must preserve explicit 3D state');
        }
        const write = new DOMMatrix();
        write.m13 = 2;
        write.m13 = 0;
        write.m11 = 4;
        if (write.is2D || write.a !== 4 || write.isIdentity) throw Error('Component accessors');

        const scale = new DOMMatrix().scaleSelf(2, undefined, 1, 4, 5);
        if (!scale.is2D) throw Error('2D scale');
        point(scale, {x: 4, y: 5}, [4, 5, 0, 1]);
        point(scale, {x: 5, y: 6}, [6, 7, 0, 1]);
        const scale3d = new DOMMatrix().scale3dSelf(3, 1, 2, 4);
        if (scale3d.is2D) throw Error('3D scale');
        point(scale3d, {x: 1, y: 2, z: 4}, [1, 2, 4, 1]);
        point(scale3d, {x: 3, y: 3, z: 5}, [7, 5, 7, 1]);
        if (new DOMMatrix().scaleSelf(1, 1, 1, 0, 0, 2).is2D) throw Error('Z origin');

        const zRotation = new DOMMatrix().rotateSelf(90);
        const xyzRotation = new DOMMatrix().rotateSelf(90, 90, 90);
        if (!zRotation.is2D || xyzRotation.is2D || zRotation.a !== 0 || zRotation.b !== 1) {
            throw Error('Rotation dimensionality and exact quarter turn');
        }
        if (!new DOMMatrix().rotateSelf(360).isIdentity ||
            !new DOMMatrix().rotateAxisAngleSelf(0, 0, 1, -360).isIdentity) {
            throw Error('A full turn must produce the identity');
        }
        point(zRotation, {x: 1}, [0, 1, 0, 1]);
        point(xyzRotation, {y: 1}, [0, 1, 0, 1]);
        point(new DOMMatrix().rotateAxisAngleSelf(0, 0, -4, 90), {x: 1}, [0, -1, 0, 1]);
        point(new DOMMatrix().rotateAxisAngleSelf(2, 2, 2, 120), {x: 1}, [0, 1, 0, 1]);
        point(new DOMMatrix().rotateFromVectorSelf(0, 3), {x: 1}, [0, 1, 0, 1]);
        point(new DOMMatrix().skewXSelf(45), {y: 2}, [2, 2, 0, 1]);
        point(new DOMMatrix().skewYSelf(45), {x: 2}, [2, 2, 0, 1]);
        return true;
    })()"#,
    );
}

#[test]
fn matrix_argument_conversion_and_inversion_preserve_the_matrix_contract() {
    check(
        r#"(() => {
        const matrix = new DOMMatrix([1, 0, 0, 1, 4, 5]);
        for (const dictionary of [{a: 1, m11: 2}, {is2D: true, m43: 1}, 42]) {
            try {
                matrix.multiplySelf(dictionary);
                throw Error('Invalid matrix dictionary accepted');
            } catch (error) {
                if (!(error instanceof TypeError) || matrix.e !== 4 || !matrix.is2D) throw error;
            }
        }
        if (!DOMMatrix.fromMatrix({a: NaN, m11: NaN, b: -0, m12: 0}).is2D) {
            throw Error('Equivalent aliases must be accepted');
        }
        let conversions = 0;
        matrix.scale3dSelf({valueOf() { conversions++; return 2; }});
        if (conversions !== 1 || matrix.m33 !== 2) throw Error('Scale converts its input once');

        const transform = new DOMMatrix().translateSelf(3, 4, 5)
            .rotateAxisAngleSelf(1, 2, 3, 37).scaleSelf(2, 3, 4);
        const inverted = new DOMMatrix(transform);
        const returned = inverted.invertSelf();
        const result = transform.multiply(inverted);
        if (returned !== inverted || inverted.is2D || result.is2D) throw Error('3D inverse state');
        for (let column = 1; column <= 4; column++) {
            for (let row = 1; row <= 4; row++) {
                if (!(Math.abs(result[`m${column}${row}`] - (column === row ? 1 : 0)) < 1e-10)) {
                    throw Error('3D inverse coefficients');
                }
            }
        }

        const inverse2d = new DOMMatrix([2, 0, 0, 4, 6, 8]).invertSelf();
        if (!inverse2d.is2D || [inverse2d.a, inverse2d.d, inverse2d.e, inverse2d.f].join(',') !== '0.5,0.25,-3,-2') {
            throw Error('2D inverse coefficients');
        }
        const tiny = new DOMMatrix([
            1, 0, 0, 0, 1, 1e-200, 0, 0, 1, 0, 1e-200, 0, 1, 0, 0, 1e-200,
        ]).invertSelf();
        if (tiny.is2D || tiny.m22 !== 1e200 || tiny.m33 !== 1e200 || tiny.m44 !== 1e200) {
            throw Error('Small invertible scale');
        }
        for (const coefficients of [
            [1, 1, 1, 1, 1, 1],
            [11, 11, 15, 15, 0, 0],
            [1, 2, 3, 0, 1, 1, 2, 0, 1, 3, 4, 0, 0, 0, 0, 1],
        ]) {
            const singular = new DOMMatrix(coefficients);
            if (singular.invertSelf() !== singular || singular.is2D || singular.isIdentity) {
                throw Error('Singular inverse state');
            }
            for (let column = 1; column <= 4; column++) {
                for (let row = 1; row <= 4; row++) {
                    if (!Number.isNaN(singular[`m${column}${row}`])) throw Error('Singular coefficient');
                }
            }
        }
        const infiniteTranslation = new DOMMatrix().translateSelf(Infinity);
        const infiniteScale = new DOMMatrix().scaleSelf(Infinity, 2);
        if (!infiniteTranslation.is2D || infiniteTranslation.e !== Infinity || infiniteTranslation.f !== 0 ||
            !infiniteScale.is2D || infiniteScale.a !== Infinity || infiniteScale.b !== 0) {
            throw Error('Identity must preserve the components of a non-finite transform');
        }
        return true;
    })()"#,
    );
}

#[test]
fn css_transform_strings_replace_the_whole_matrix_or_throw_without_changing_it() {
    check(
        r#"(() => {
        const matrix = new DOMMatrix().translateSelf(0, 0, 7);
        const source = 'translateX(calc(2 * 2.5px)) translateY(1in) scale(2, 3)';
        if (matrix.setMatrixValue(source) !== matrix || !matrix.is2D || matrix.m43 !== 0 ||
            [matrix.a, matrix.d, matrix.e, matrix.f].join(',') !== '2,3,5,96' ||
            new DOMMatrix(source).e !== 5) throw Error('CSS list and absolute units');

        for (const invalid of [' ', '/**/', 'inherit', 'scale(2,) translateX(3px)',
            'translateX(10%)', 'translateX(1em)', 'translateX(1e-100)', 'translateX(1e-400)',
            'scale(sign(1em))', 'scale(calc(1 + 50%))', 'rotate(calc(1deg+ 2deg))', 'perspective(-1px)',
            'matrix(1,0,0,1,4,5) nonsense', 'translate(3px, 4px) scale(2, invalid)']) {
            try {
                matrix.setMatrixValue(invalid);
                throw Error('Accepted ' + invalid);
            } catch (error) {
                if (error.name !== 'SyntaxError' || !matrix.is2D || matrix.e !== 5 || matrix.f !== 96) {
                    throw error;
                }
            }
        }

        const skew = new DOMMatrix('skew(45deg, 45deg)');
        if (!skew.is2D || skew.a !== 1 || skew.d !== 1 ||
            !(Math.abs(skew.b - 1) < 1e-10 && Math.abs(skew.c - 1) < 1e-10)) throw Error('CSS skew');

        const precision = 1.123456789012345;
        if (new DOMMatrix(`matrix(1, 0, 0, 1, /**/ ${precision}, 0)`).e !== precision ||
            new DOMMatrix(`translateX(${precision}px)`).e !== precision ||
            new DOMMatrix('scale(50%)').a !== 0.5) throw Error('CSS numeric tokens');
        if (!new DOMMatrix('rotate(1turn)').isIdentity) throw Error('CSS full turn');

        matrix.setMatrixValue('perspective(calc(0px - 2px))');
        if (matrix.is2D || matrix.m34 !== -1) throw Error('Clamp a calculated perspective length');
        matrix.setMatrixValue('translateZ(0px)');
        if (matrix.is2D || !matrix.isIdentity) throw Error('CSS 3D identity');
        matrix.setMatrixValue('perspective(200px) translate3d(3px, 4px, 5px)');
        if (matrix.is2D || matrix.m34 !== -0.005 || matrix.m43 !== 5 || matrix.m44 !== 0.975) {
            throw Error('CSS 3D perspective');
        }
        matrix.setMatrixValue('matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,10,20,30,1)');
        if (matrix.is2D || matrix.m43 !== 30) throw Error('CSS matrix3d');
        for (const reset of ['/**/NONE', '']) {
            matrix.translateSelf(0, 0, 1).setMatrixValue(reset);
            if (!matrix.is2D || !matrix.isIdentity) throw Error('CSS identity reset');
        }
        return true;
    })()"#,
    );
}
