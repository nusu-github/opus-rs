# Option R1 Standalone Gappa 1.4.1 Smoke Proof
# Proves exact IEEE 754 binary32 RNE half-ULP bounds for:
#   1. Explicit FMA:           y_fma  = fmadd(a, x, b)
#   2. 2-op FMA MDCT rotation: rot_re = fmadd(c, x, mul(s, y))

@rnd = float<ieee_32, ne>;

# Exact IEEE 754 binary32 inputs
a = rnd(a_);
x = rnd(x_);
b = rnd(b_);
c = rnd(c_);
s = rnd(s_);
y = rnd(y_);

# 1. Single explicit FMA (single rounding) vs exact real value
y_fma = rnd(a * x + b);
M_fma = a * x + b;

# 2. 2-op explicit FMA Givens/MDCT rotation vs exact real value
sy = rnd(s * y);
rot_re = rnd(c * x + sy);
M_rot_re = c * x + s * y;

{
  a in [-1, 1] /\ x in [-1, 1] /\ b in [-1, 1] /\
  c in [-1, 1] /\ s in [-1, 1] /\ y in [-1, 1]
->
  |y_fma - M_fma| <= 1b-24 /\
  |rot_re - M_rot_re| <= 3b-25
}

rot_re - M_rot_re -> (rot_re - (c * x + sy)) + (sy - s * y);
