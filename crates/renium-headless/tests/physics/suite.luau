--!native
--!optimize 2
-- Many small physics stages far apart. Every body is recorded bit for bit by the number of physics steps since the release, never by time.
local Http, Run, Physics, Assets = game:GetService("HttpService"), game:GetService("RunService"), game:GetService("PhysicsService"), game:GetService("AssetService")
local V, C, A, E = Vector3.new, CFrame.new, CFrame.Angles, Enum
local SPACE, WIDE = 400, 12

local Suite = {}
local groups, order = {}, {}
local root, O, now, statics -- the folder, the stage's origin, its number, the read-outs before release
local bodies, owner, probes, probeOwner, starts, frames, held, events, clock

local function make(class, props, parent)
	local i = Instance.new(class)
	for k, v in props or {} do i[k] = v end
	i.Parent = parent or root
	return i
end
local function track(p, name)
	table.insert(bodies, p); table.insert(owner, { now, name or p.Name })
	return p
end
-- a body that waits, anchored, for the release
local function P(size, cf, props, class)
	local p = Instance.new(class or "Part")
	p.Size, p.CFrame, p.Anchored = size, O * cf, true
	for k, v in props or {} do p[k] = v end
	p.Parent = root
	table.insert(held, p)
	return track(p)
end
-- a thing that stays
local function F(size, cf, props, class)
	local p = Instance.new(class or "Part")
	p.Size, p.CFrame, p.Anchored = size, O * cf, true
	for k, v in props or {} do p[k] = v end
	p.Parent = root
	return p
end
local function floor(props, size) return F(V(size or 60, 2, size or 60), C(0, -1, 0), props) end
local function at(p, cf) return make("Attachment", { CFrame = cf or CFrame.identity }, p) end
local function J(class, a, ca, b, cb, props)
	local j = Instance.new(class)
	j.Attachment0, j.Attachment1 = at(a, ca), at(b, cb)
	for k, v in props or {} do j[k] = v end
	j.Parent = b
	return j
end
local function old(class, a, b, c0, c1, props)
	local j = Instance.new(class)
	j.Part0, j.Part1, j.C0, j.C1 = a, b, c0 or a.CFrame:ToObjectSpace(b.CFrame), c1 or CFrame.identity
	for k, v in props or {} do j[k] = v end
	j.Parent = a
	return j
end
local function glue(a, b) return make("WeldConstraint", { Part0 = a, Part1 = b }, a) end
local function go(f) table.insert(starts, f) end
local function spin(p, v, w) go(function() p.AssemblyLinearVelocity, p.AssemblyAngularVelocity = v, w or Vector3.zero end) end
local function note(kind, a, b) table.insert(events, { frames.last or 0, clock.Position.X * 256, kind, a, b }) end
local function watch(p, name)
	p.Touched:Connect(function(q) note("touch", name, q.Name) end)
	p.TouchEnded:Connect(function(q) note("end", name, q.Name) end)
	return p
end
-- up to 18 numbers a frame that are no body
local function probe(name, f) table.insert(probes, f); table.insert(probeOwner, { now, name }) end
local function stage(group, name, f, origin) table.insert(order, { group = group, name = name, f = f, origin = origin }); groups[group] = true end
local function matter(...) return PhysicalProperties.new(...) end

local SHAPES = { "Block", "Ball", "Cylinder", "Wedge", "CornerWedge" }
for _, shape in SHAPES do
	local s = { Shape = E.PartType[shape] }
	local size = if shape == "Ball" then V(3, 3, 3) else V(2, 3, 2.5)
	stage("shape", "drop " .. shape, function() floor(); spin(watch(P(size, C(0, 12, 0) * A(.4, .7, .2), s), "a"), V(4, 0, 1), V(3, 5, 1)) end)
	stage("shape", "slope " .. shape, function()
		F(V(30, 2, 90), C(0, 20, 0) * A(math.rad(25), 0, 0)); floor(nil, 120)
		P(size, C(0, 24, -30) * A(math.rad(25), 0, if shape == "Cylinder" then 0 else .1), s)
	end)
	stage("shape", "bounce " .. shape, function()
		local rubber = matter(1, .3, 1, 1, 1)
		floor({ CustomPhysicalProperties = rubber }); s.CustomPhysicalProperties = rubber; P(size, C(0, 15, 0) * A(.1, 0, .3), s); s.CustomPhysicalProperties = nil
	end)
end

local function ell() -- an L of two boxes, so that hull, box and decomposition all differ
	local m = Assets:CreateEditableMesh()
	for _, b in { { V(-2, -2, -1), V(0, 2, 1) }, { V(0, -2, -1), V(3, 0, 1) } } do
		local v = {}
		for i = 0, 7 do v[i] = m:AddVertex(V(b[1 + i % 2].X, b[1 + i // 2 % 2].Y, b[1 + i // 4].Z)) end
		for _, t in { { 0, 2, 1 }, { 1, 2, 3 }, { 4, 5, 6 }, { 5, 7, 6 }, { 0, 1, 4 }, { 1, 5, 4 }, { 2, 6, 3 }, { 3, 6, 7 }, { 0, 4, 2 }, { 2, 4, 6 }, { 1, 3, 5 }, { 3, 7, 5 } } do m:AddTriangle(v[t[1]], v[t[2]], v[t[3]]) end
	end
	return Content.fromObject(m)
end
for _, f in { "Default", "Hull", "Box", "PreciseConvexDecomposition" } do
	stage("mesh", "mesh " .. f, function()
		floor()
		for i = -1, 1 do
			local p = Assets:CreateMeshPartAsync(ell(), { CollisionFidelity = E.CollisionFidelity[f] })
			p.CFrame, p.Anchored, p.Parent = O * C(i * 10, 10 + i, 0) * A(.5 + i, .2, 1.1), true, root
			table.insert(held, p); track(p)
		end
	end)
	stage("mesh", "union " .. f, function()
		floor()
		local tool = E.CollisionFidelity[f]
		local function one(cf, how)
			local a, b = F(V(5, 2, 5), cf), F(V(2, 4, 2), cf * C(1, 0, 1), { Shape = E.PartType.Block })
			local u = if how == "Union" then a:UnionAsync({ b }, tool) elseif how == "Subtract" then a:SubtractAsync({ b }, tool) else a:IntersectAsync({ b }, tool)
			a:Destroy(); b:Destroy()
			u.Anchored, u.Parent = true, root; table.insert(held, u); track(u)
		end
		one(C(-12, 9, 0) * A(.3, 0, .8), "Union"); one(C(0, 11, 0) * A(1, .4, 0), "Subtract"); one(C(12, 8, 0) * A(0, .7, 1.2), "Intersect")
	end)
end

stage("matter", "materials", function()
	F(V(110, 2, 80), C(0, 20, 0) * A(math.rad(22), 0, 0)); floor(nil, 160)
	for i, m in { "Plastic", "SmoothPlastic", "Neon", "Wood", "WoodPlanks", "Marble", "Slate", "Concrete", "Granite", "Brick", "Pebble", "Cobblestone", "CorrodedMetal", "DiamondPlate", "Foil", "Metal", "Grass", "Sand", "Fabric", "Ice", "Glass", "Rubber", "ForceField", "Asphalt" } do
		P(V(2, 2, 2), C(i * 4 - 50, 32, -28) * A(math.rad(22), 0, 0), { Material = E.Material[m] })
	end
end)
stage("matter", "friction and weights", function()
	local i = 0
	for _, f in { 0, .3, 2 } do
		for _, w in { 0, 1, 100 } do
			F(V(5, 2, 70), C(i * 6 - 24, 20, 0) * A(math.rad(20), 0, 0), { CustomPhysicalProperties = matter(1, .4, .5, 1, 1) })
			P(V(2, 2, 2), C(i * 6 - 24, 31.5, -26) * A(math.rad(20), 0, 0), { CustomPhysicalProperties = matter(1, f, .5, w, 1) }); i += 1
		end
	end
	floor(nil, 160)
end)
stage("matter", "elasticity and weights", function()
	local i = 0
	for _, e in { 0, .5, 1 } do
		for _, w in { 0, 1, 100 } do
			F(V(5, 2, 5), C(i * 6 - 24, -1, 0), { CustomPhysicalProperties = matter(1, .4, .5, 1, 1) })
			P(V(2, 2, 2), C(i * 6 - 24, 14, 0), { Shape = E.PartType.Ball, CustomPhysicalProperties = matter(1, .3, e, 1, w) }); i += 1
		end
	end
end)
stage("matter", "massless and root priority", function()
	floor()
	for i = 0, 3 do
		local a, b = P(V(6, 1, 1), C(0, 10, i * 6 - 9) * A(0, 0, .3)), nil
		b = P(V(3, 3, 3), C(0, 10, i * 6 - 9) * A(0, 0, .3) * C(4, 0, 0), { Massless = i % 2 == 1, RootPriority = if i > 1 then 10 else 0 }); glue(a, b)
	end
end)
stage("matter", "very light and very heavy", function()
	floor(nil, 200)
	P(V(.05, .05, .05), C(-60, 6, 0)); P(V(.05, .05, .05), C(-58, 6, 0), { Shape = E.PartType.Ball, CustomPhysicalProperties = matter(.01, .3, .5) })
	P(V(90, 90, 90), C(20, 60, 0) * A(0, .2, .02), { CustomPhysicalProperties = matter(100, .3, .1) })
	P(V(1, 1, 1), C(-40, .5, 0), { CustomPhysicalProperties = matter(.01, .3, .1) }); P(V(4, 4, 4), C(-40, 3.2, 0), { CustomPhysicalProperties = matter(100, .3, .1) })
end)
stage("stack", "tower", function() floor(); for i = 1, 10 do P(V(3, 1, 3), C(0, i - .5, 0)) end end)
stage("stack", "pyramid", function() floor(); for r = 0, 4 do for i = 0, 4 - r do P(V(2, 1, 2), C(i * 2.2 + r * 1.1 - 4, r + .5, 0)) end end end)
stage("stack", "dominoes", function() floor(); for i = 0, 14 do local d = P(V(.5, 4, 2), C(i * 2 - 14, 2, 0)); if i == 0 then spin(d, V(6, 0, 0), V(0, 0, -3)) end end end)
stage("stack", "wall and ball", function()
	floor(); for r = 0, 3 do for i = 0, 3 do P(V(3, 1.5, 1.5), C(i * 3 - 4.5 + r % 2 * 1.5, r * 1.5 + .75, 0)) end end
	spin(P(V(3, 3, 3), C(0, 4, -20), { Shape = E.PartType.Ball, CustomPhysicalProperties = matter(5, .3, .5) }), V(0, 0, 90))
end)
stage("pile", "pile", function()
	floor(); local r = Random.new(5)
	for i = 1, 30 do P(V(r:NextNumber(1, 3), r:NextNumber(1, 3), r:NextNumber(1, 3)), C(r:NextNumber(-3, 3), 3 + i * 2, r:NextNumber(-3, 3)) * A(r:NextNumber(0, 6), r:NextNumber(0, 6), 0)) end
end)

for n = 1, 20 do -- twenty piles a hair apart from each other: true copies fall bit for bit alike, so they would count as one
	stage("piles", "pile " .. n, function()
		floor(nil, 90); local r = Random.new(5)
		for i = 1, 30 do P(V(r:NextNumber(1, 3), r:NextNumber(1, 3), r:NextNumber(1, 3)), C(r:NextNumber(-3, 3), 3 + i * 2 + n / 100, r:NextNumber(-3, 3)) * A(r:NextNumber(0, 6), r:NextNumber(0, 6), 0)) end
	end)
end

stage("filter", "collision groups", function()
	for _, g in { "Pass", "Block" } do if not Physics:IsCollisionGroupRegistered(g) then Physics:RegisterCollisionGroup(g) end end
	Physics:CollisionGroupSetCollidable("Pass", "Block", false)
	floor(); F(V(20, 1, 20), C(0, 8, 0), { CollisionGroup = "Block" })
	watch(P(V(2, 2, 2), C(-4, 14, 0), { CollisionGroup = "Pass", Name = "pass" }), "pass"); watch(P(V(2, 2, 2), C(4, 14, 0), { Name = "plain" }), "plain")
end)
stage("filter", "CanCollide CanTouch CanQuery", function()
	floor(); local net = F(V(30, 1, 10), C(0, 8, 0), { CanCollide = false, Name = "net" })
	watch(P(V(2, 2, 2), C(-8, 14, 0), { Name = "a" }), "a"); P(V(2, 2, 2), C(0, 14, 0), { CanTouch = false, Name = "b" }).Touched:Connect(function() note("touch", "b", "") end)
	watch(P(V(2, 2, 2), C(8, 14, 0), { CanCollide = false, CanQuery = false, Name = "c" }), "c"); watch(net, "net")
end)
stage("filter", "NoCollisionConstraint", function()
	floor(); local plate = F(V(20, 1, 20), C(0, 8, 0)); local a = P(V(2, 2, 2), C(0, 14, 0) * A(.2, .1, 0)); P(V(2, 2, 2), C(5, 14, 0))
	make("NoCollisionConstraint", { Part0 = a, Part1 = plate }, a)
end)
for _, v in { 100, 500, 2000, 10000 } do
	stage("fast", "small at " .. v, function()
		F(V(30, 30, .2), C(0, 15, 0), { Name = "thin" }); F(V(60, 60, 40), C(0, 15, 60), { Name = "back" }); floor(nil, 200)
		for i, shape in SHAPES do spin(watch(P(V(.3, .3, .3), C(i * 4 - 12, 15, -20), { Shape = E.PartType[shape] }), shape), V(0, 0, v)) end
	end)
end
for _, d in { 1e5, 1e6 } do
	stage("far", "far " .. d, function() floor(); P(V(2, 3, 2), C(0, 12, 0) * A(.4, .7, .2)); P(V(3, 3, 3), C(8, 9, 0), { Shape = E.PartType.Ball }) end, V(d, 0, d))
end
stage("fall", "FallenPartsDestroyHeight", function()
	for i = 0, 2 do
		local p = P(V(2, 2, 2), C(i * 6, -440 + i * 30, 0)); p.AncestryChanged:Connect(function() note("gone", "p" .. i, "") end)
	end
end)

local HANG = { -- a fixed block, the joint, a body with a second one on a ball socket
	{ "HingeConstraint", "free", {} },
	{ "HingeConstraint", "limits", { LimitsEnabled = true, LowerAngle = -30, UpperAngle = 60, Restitution = .5 } },
	{ "HingeConstraint", "motor", { ActuatorType = E.ActuatorType.Motor, AngularVelocity = 5, MotorMaxTorque = 1e5, MotorMaxAcceleration = 50 } },
	{ "HingeConstraint", "servo", { ActuatorType = E.ActuatorType.Servo, TargetAngle = 120, AngularSpeed = 2, ServoMaxTorque = 1e5, AngularResponsiveness = 30 } },
	{ "PrismaticConstraint", "free", {} },
	{ "PrismaticConstraint", "limits", { LimitsEnabled = true, LowerLimit = -5, UpperLimit = 5, Restitution = .4 } },
	{ "PrismaticConstraint", "motor", { ActuatorType = E.ActuatorType.Motor, Velocity = -3, MotorMaxForce = 1e6, MotorMaxAcceleration = 40 } },
	{ "PrismaticConstraint", "servo", { ActuatorType = E.ActuatorType.Servo, TargetPosition = 6, Speed = 4, ServoMaxForce = 1e6, LinearResponsiveness = 20 } },
	{ "CylindricalConstraint", "limits", { LimitsEnabled = true, LowerLimit = -4, UpperLimit = 4, AngularLimitsEnabled = true, LowerAngle = -40, UpperAngle = 70, InclinationAngle = 20 } },
	{ "CylindricalConstraint", "motor and servo", { InclinationAngle = 30, AngularActuatorType = E.ActuatorType.Motor, AngularVelocity = 4, MotorMaxTorque = 1e5, ActuatorType = E.ActuatorType.Servo, TargetPosition = 5, Speed = 3, ServoMaxForce = 1e6 } },
	{ "BallSocketConstraint", "free", {} },
	{ "BallSocketConstraint", "limits", { LimitsEnabled = true, UpperAngle = 40, TwistLimitsEnabled = true, TwistLowerAngle = -20, TwistUpperAngle = 20, Restitution = .3 } },
	{ "BallSocketConstraint", "friction", { MaxFrictionTorque = 2000 } },
	{ "UniversalConstraint", "free", {} },
	{ "UniversalConstraint", "limits", { LimitsEnabled = true, MaxAngle = 30, Restitution = .2 } },
	{ "RopeConstraint", "rope", { Length = 8, Restitution = .5 } },
	{ "RopeConstraint", "winch", { Length = 10, WinchEnabled = true, WinchTarget = 4, WinchSpeed = 2, WinchForce = 1e6, WinchResponsiveness = 45 } },
	{ "RodConstraint", "rod", { Length = 6 } },
	{ "RodConstraint", "limits", { Length = 6, LimitsEnabled = true, LimitAngle0 = 40, LimitAngle1 = 60 } },
	{ "SpringConstraint", "spring", { FreeLength = 4, Stiffness = 800, Damping = 5 } },
	{ "SpringConstraint", "limits", { FreeLength = 4, Stiffness = 400, Damping = 2, LimitsEnabled = true, MinLength = 3, MaxLength = 7 } },
	{ "TorsionSpringConstraint", "torsion", { Stiffness = 3000, Damping = 60, LimitsEnabled = true, MaxAngle = 80 } },
	{ "PlaneConstraint", "plane", {} },
	{ "RigidConstraint", "rigid", {} },
}
for _, h in HANG do
	stage("constraint", h[1]:gsub("Constraint", "") .. " " .. h[2], function()
		local base = F(V(2, 2, 2), C(0, 30, 0))
		local a = P(V(5, 1, 1.5), C(3.5, 30, 0)); local b = P(V(4, 1, 1), C(8, 30, 0))
		J(h[1], base, C(1, 0, 0), a, C(-2.5, 0, 0), h[3]); J("BallSocketConstraint", a, C(2.5, 0, 0), b, C(-2, 0, 0))
		spin(b, V(0, 0, 12), V(0, 2, 0))
	end)
end
for _, class in { "Weld", "ManualWeld", "Snap", "Glue", "Motor", "Motor6D", "Rotate", "RotateP", "RotateV", "VelocityMotor" } do
	stage("joint", class, function()
		floor(); local a, b = P(V(4, 1, 2), C(0, 12, 0)), P(V(4, 1, 2), C(4, 12, 0))
		local j = old(class, a, b, C(2, 0, 0) * A(0, .1, 0), C(-2, 0, 0))
		if class == "Motor" or class == "Motor6D" then go(function() j.MaxVelocity, j.DesiredAngle = .03, 1.5 end) elseif class == "VelocityMotor" then j.DesiredAngle, j.MaxVelocity = 5, .05 end
		spin(a, V(3, 0, 0), V(0, 3, 1))
	end)
end

local function drifting(name, f, twins)
	stage("mover", name, function()
		floor(nil, 120); local a = P(V(3, 2, 4), C(0, 20, 0) * A(.2, .4, .1)); f(a, if twins then P(V(2, 2, 2), C(10, 24, 3)) else nil)
		spin(a, V(5, 2, 0), V(1, 0, 2))
	end)
end
local ONE_P, ONE_O = E.PositionAlignmentMode.OneAttachment, E.OrientationAlignmentMode.OneAttachment
local function on(p, class, props, cf) props.Attachment0 = at(p, cf); return make(class, props, p) end
drifting("AlignPosition", function(a) on(a, "AlignPosition", { Mode = ONE_P, Position = (O * C(10, 25, 5)).Position, MaxForce = 1e5, MaxVelocity = 20, Responsiveness = 15 }) end)
drifting("AlignPosition rigid", function(a) on(a, "AlignPosition", { Mode = ONE_P, Position = (O * C(10, 25, 5)).Position, RigidityEnabled = true }) end)
drifting("AlignPosition per axis", function(a) on(a, "AlignPosition", { Mode = ONE_P, Position = (O * C(10, 25, 5)).Position, ForceLimitMode = E.ForceLimitMode.PerAxis, MaxAxesForce = V(1e4, 2e4, 100), Responsiveness = 25 }) end)
drifting("AlignPosition two", function(a, b) J("AlignPosition", a, C(1, 0, 0), b, C(), { ReactionForceEnabled = true, MaxForce = 5e4, Responsiveness = 10 }) end, true)
drifting("AlignOrientation", function(a) on(a, "AlignOrientation", { Mode = ONE_O, CFrame = A(1, .5, .2), MaxTorque = 1e5, Responsiveness = 12 }) end)
drifting("AlignOrientation rigid", function(a) on(a, "AlignOrientation", { Mode = ONE_O, CFrame = A(1, .5, .2), RigidityEnabled = true }) end)
for _, t in E.AlignType:GetEnumItems() do
	drifting("AlignOrientation " .. t.Name, function(a) on(a, "AlignOrientation", { Mode = ONE_O, AlignType = t, CFrame = A(1, .5, .2), PrimaryAxis = V(0, 1, 0), LookAtPosition = (O * C(30, 5, 9)).Position, MaxTorque = 1e5, Responsiveness = 30 }) end)
end
for _, m in E.VelocityConstraintMode:GetEnumItems() do
	drifting("LinearVelocity " .. m.Name, function(a) on(a, "LinearVelocity", { VelocityConstraintMode = m, VectorVelocity = V(3, 1, 2), LineDirection = V(0, 1, 0), LineVelocity = 2, PlaneVelocity = Vector2.new(3, -2), MaxForce = 1e5 }) end)
end
drifting("LinearVelocity relative, per axis", function(a) on(a, "LinearVelocity", { RelativeTo = E.ActuatorRelativeTo.Attachment0, VectorVelocity = V(6, 0, 0), ForceLimitMode = E.ForceLimitMode.PerAxis, MaxAxesForce = V(1e4, 5e4, 1e3) }) end)
drifting("AngularVelocity", function(a) on(a, "AngularVelocity", { AngularVelocity = V(0, 6, 1), MaxTorque = 5e4 }) end)
drifting("AngularVelocity relative", function(a) on(a, "AngularVelocity", { AngularVelocity = V(2, 3, 0), MaxTorque = 5e4, RelativeTo = E.ActuatorRelativeTo.Attachment0 }) end)
drifting("VectorForce", function(a) on(a, "VectorForce", { Force = V(100, 4000, 0), ApplyAtCenterOfMass = true, RelativeTo = E.ActuatorRelativeTo.World }) end)
drifting("VectorForce off centre", function(a) on(a, "VectorForce", { Force = V(0, 3000, 0) }, C(1, 0, 1)) end)
drifting("LineForce", function(a, b) J("LineForce", a, C(1, 0, 0), b, C(), { Magnitude = 6000, ReactionForceEnabled = true }) end, true)
drifting("LineForce inverse square", function(a, b) J("LineForce", a, C(), b, C(), { InverseSquareLaw = true, Magnitude = 9e5, MaxForce = 8000, ApplyAtCenterOfMass = true }) end, true)
drifting("Torque", function(a) on(a, "Torque", { Torque = V(500, 2000, 0) }) end)
drifting("BodyPosition", function(a) make("BodyPosition", { Position = (O * C(5, 25, 5)).Position, MaxForce = V(1e5, 1e5, 1e5), P = 8000, D = 800 }, a) end)
drifting("BodyVelocity", function(a) make("BodyVelocity", { Velocity = V(2, 3, 1), MaxForce = V(1e4, 1e5, 1e4) }, a) end)
drifting("BodyGyro", function(a) make("BodyGyro", { CFrame = A(0, 1, .4), MaxTorque = V(1e5, 1e5, 1e5), P = 5000, D = 300 }, a) end)
drifting("BodyAngularVelocity", function(a) make("BodyAngularVelocity", { AngularVelocity = V(0, 5, 0), MaxTorque = V(1e5, 1e5, 1e5) }, a) end)
drifting("BodyForce", function(a) make("BodyForce", { Force = V(0, 3500, 200) }, a) end)
drifting("BodyThrust", function(a) make("BodyThrust", { Force = V(0, 3500, 0), Location = V(.5, 0, 0) }, a) end)
drifting("RocketPropulsion", function(a, b) local r = make("RocketPropulsion", { Target = b, MaxThrust = 9000, MaxSpeed = 30, ThrustP = 5 }, a); go(function() r:Fire() end) end, true)
stage("mover", "impulses", function()
	floor(nil, 160); local p = {}
	for i = 1, 3 do p[i] = P(V(2, 3, 2), C(i * 8 - 16, 5, 0)) end
	go(function() p[1]:ApplyImpulse(V(900, 1800, 0)); p[2]:ApplyAngularImpulse(V(300, 500, 100)); p[3]:ApplyImpulseAtPosition(V(0, 1200, 200), (O * C(9, 5, 1)).Position) end)
end)

stage("terrain", "hills", function()
	local T = workspace.Terrain
	T:FillBlock(O * C(0, -8, 0), V(120, 16, 120), E.Material.Grass)
	for i = 0, 8 do T:FillBall((O * C(i % 3 * 24 - 24, -2, i // 3 * 24 - 24)).Position, 9, if i % 2 == 0 then E.Material.Rock else E.Material.Ice) end
	for i, shape in SHAPES do P(V(3, 3, 3), C(i * 9 - 27, 18, -10) * A(.2, .3, .4), { Shape = E.PartType[shape] }) end
end)
stage("terrain", "water", function()
	local T = workspace.Terrain
	T:FillBlock(O * C(0, -20, 0), V(120, 16, 120), E.Material.Sand); T:FillBlock(O * C(0, -2, 0), V(112, 20, 112), E.Material.Water)
	for i, d in { .1, .3, .6, .9, 1.1, 3 } do
		P(V(4, 3, 4), C(i * 12 - 42, 14, -10) * A(.1, 0, .3), { CustomPhysicalProperties = matter(d, .3, .5) }); P(V(4, 4, 4), C(i * 12 - 42, 14, 10), { Shape = E.PartType.Ball, CustomPhysicalProperties = matter(d, .3, .5) })
	end
	spin(P(V(8, 1.5, 14), C(0, 12, 30), { CustomPhysicalProperties = matter(.4, .3, .5) }), V(0, 0, -15))
end)
for _, joints in { 0, 1 } do
	stage("explosion", "explosion, joints " .. joints, function()
		floor(nil, 200); local last
		for i = 0, 7 do
			local p = P(V(2, 2, 2), C(math.cos(i * math.pi / 4) * 7, 1.1, math.sin(i * math.pi / 4) * 7)); if i % 2 == 1 then old("Weld", last, p) end; last = p
		end
		go(function() local e = make("Explosion", { Position = (O * C(.5, 1, .3)).Position, BlastRadius = 10, BlastPressure = 2e5, DestroyJointRadiusPercent = joints, ExplosionType = E.ExplosionType.NoCraters }); e.Hit:Connect(function(p) note("hit", p.Name, "") end) end)
	end)
end

stage("vehicle", "hinge car with springs", function()
	floor(nil, 380); F(V(20, 2, 10), C(0, 0, -30) * A(.1, 0, 0)); local body = P(V(6, 1, 11), C(0, 4, 0))
	for _, s in { V(-4, -1, -4), V(4, -1, -4), V(-4, -1, 4), V(4, -1, 4) } do
		local hub, wheel = P(V(1, 1, 1), C(s + V(0, 4, 0))), P(V(1, 3, 3), C(s * V(1.4, 1, 1) + V(0, 4, 0)), { Shape = E.PartType.Cylinder })
		J("PrismaticConstraint", body, C(s) * A(0, 0, math.pi / 2), hub, A(0, 0, math.pi / 2), { LimitsEnabled = true, LowerLimit = -1, UpperLimit = 1 })
		J("SpringConstraint", body, C(s + V(0, 2, 0)), hub, C(), { FreeLength = 2.4, Stiffness = 3000, Damping = 150 })
		J("HingeConstraint", hub, C(), wheel, C(), { ActuatorType = E.ActuatorType.Motor, AngularVelocity = -12, MotorMaxTorque = 4e4 })
	end
end)
stage("vehicle", "VehicleSeat", function()
	floor(nil, 380); local seat = P(V(4, 1, 8), C(0, 3, 0), { MaxSpeed = 25, Torque = 10, TurnSpeed = 1 }, "VehicleSeat")
	for _, s in { V(-2.5, -1, -3), V(2.5, -1, -3), V(-2.5, -1, 3), V(2.5, -1, 3) } do
		local w = P(V(1, 2.6, 2.6), C(s + V(0, 3, 0)), { Shape = E.PartType.Cylinder })
		J("HingeConstraint", seat, C(s), w, C(), {})
	end
	go(function() seat.ThrottleFloat, seat.SteerFloat = 1, .3 end)
end)

stage("query", "queries of a moving scene", function()
	floor(); local base = F(V(2, 2, 2), C(0, 8, 0)); local bar = P(V(1, 2, 24), C(0, 10, 0), { Name = "bar" })
	J("HingeConstraint", base, C(0, 1, 0) * A(0, 0, math.pi / 2), bar, C(0, -1, 0) * A(0, 0, math.pi / 2), { ActuatorType = E.ActuatorType.Motor, AngularVelocity = 2, MotorMaxTorque = 1e6 })
	local ball = P(V(4, 4, 4), C(8, 14, 0), { Shape = E.PartType.Ball, Name = "ball" }); local zone = F(V(12, 12, 6), C(6, 8, 6), { CanCollide = false, CanQuery = false }); local at0 = O
	local over = OverlapParams.new(); over.FilterDescendantsInstances = { zone }
	local function hit(r) if r then return r.Position.X, r.Position.Y, r.Position.Z, r.Normal.X, r.Distance end return 0, 0, 0, 0, -1 end
	probe("casts", function()
		local a, b, c, d, e = hit(workspace:Raycast((at0 * C(9, 30, 3)).Position, V(0, -40, 0)))
		local f, g, h, i, j = hit(workspace:Blockcast(at0 * C(-20, 10, 4) * A(.1, .2, 0), V(1, 2, 1), V(40, 0, 0)))
		local k, l, m, n, o = hit(workspace:Spherecast((at0 * C(7, 30, -5)).Position, 1.5, V(0, -40, 0)))
		return a, b, c, d, e, f, g, h, i, j, k, l, m, n, o
	end)
	probe("overlaps", function()
		local s = hit(workspace:Shapecast(zone, V(0, -20, 0)))
		local com = bar.AssemblyCenterOfMass; local v = ball:GetVelocityAtPosition((at0 * C(1, 2, 3)).Position)
		return #workspace:GetPartsInPart(zone, over), #workspace:GetPartBoundsInRadius(at0.Position + V(8, 5, 0), 6, over), #workspace:GetPartBoundsInBox(at0 * C(0, 10, 10), V(6, 6, 6), over), #ball:GetTouchingParts(), s, com.X, com.Y, com.Z, bar.AssemblyMass, v.X, v.Y, v.Z
	end)
end)

-- wind and air, for the place whose Workspace has FluidForces on
stage("aero", "sheets and wings", function()
	floor(nil, 200)
	for i = 0, 5 do
		local p = P(V(8, .2, 8 - i), C(i * 14 - 35, 60, 0) * A(.1 * i, .3, .05 * i), { CustomPhysicalProperties = matter(.1, .3, .5), EnableFluidForces = i ~= 5 }); if i == 4 then spin(p, V(0, 0, -80), V(0, 0, 4)) end
	end
	P(V(5, 5, 5), C(0, 50, 30), { Shape = E.PartType.Ball, CustomPhysicalProperties = matter(.02, .3, .5) })
end)

local R6 = { -- part, size, joint, on which part, C0, C1
	{ "Torso", V(2, 2, 1), "RootJoint", "HumanoidRootPart", C(0, 0, 0, -1, 0, 0, 0, 0, 1, 0, 1, 0), C(0, 0, 0, -1, 0, 0, 0, 0, 1, 0, 1, 0) },
	{ "Head", V(2, 1, 1), "Neck", "Torso", C(0, 1, 0, -1, 0, 0, 0, 0, 1, 0, 1, 0), C(0, -.5, 0, -1, 0, 0, 0, 0, 1, 0, 1, 0) },
	{ "Right Arm", V(1, 2, 1), "Right Shoulder", "Torso", C(1, .5, 0, 0, 0, 1, 0, 1, 0, -1, 0, 0), C(-.5, .5, 0, 0, 0, 1, 0, 1, 0, -1, 0, 0) },
	{ "Left Arm", V(1, 2, 1), "Left Shoulder", "Torso", C(-1, .5, 0, 0, 0, -1, 0, 1, 0, 1, 0, 0), C(.5, .5, 0, 0, 0, -1, 0, 1, 0, 1, 0, 0) },
	{ "Right Leg", V(1, 2, 1), "Right Hip", "Torso", C(1, -1, 0, 0, 0, 1, 0, 1, 0, -1, 0, 0), C(.5, 1, 0, 0, 0, 1, 0, 1, 0, -1, 0, 0) },
	{ "Left Leg", V(1, 2, 1), "Left Hip", "Torso", C(-1, -1, 0, 0, 0, -1, 0, 1, 0, 1, 0, 0), C(-.5, 1, 0, 0, 0, -1, 0, 1, 0, 1, 0, 0) },
}
function Suite.r6(cf, parent)
	local m = Instance.new("Model"); m.Name = "R6"
	local parts = { HumanoidRootPart = make("Part", { Name = "HumanoidRootPart", Size = V(2, 2, 1), CFrame = cf, Transparency = 1, CanCollide = false }, m) }
	for _, d in R6 do
		local on_ = parts[d[4]]; local p = make("Part", { Name = d[1], Size = d[2], CFrame = on_.CFrame * d[5] * d[6]:Inverse() }, m)
		parts[d[1]] = p; make("Motor6D", { Name = d[3], Part0 = on_, Part1 = p, C0 = d[5], C1 = d[6], MaxVelocity = .1 }, on_)
	end
	make("SpecialMesh", { Scale = V(1.25, 1.25, 1.25) }, parts.Head)
	m.PrimaryPart = parts.HumanoidRootPart
	local h = make("Humanoid", { RigType = E.HumanoidRigType.R6 }, m); make("Animator", nil, h)
	m.Parent = parent
	return m, h, parts
end
local function person(r15, cf)
	local m, h
	if r15 then
		m = game:GetService("Players"):CreateHumanoidModelFromDescription(Instance.new("HumanoidDescription"), E.HumanoidRigType.R15); h = m.Humanoid
		m.Animate:Destroy() -- draws its idle poses by chance
		m:PivotTo(O * cf); m.Parent = root
	else
		m, h = Suite.r6(O * cf, root)
	end
	for _, p in m:GetDescendants() do if p:IsA("BasePart") then p.Anchored = true; table.insert(held, p) end end -- a limb that hangs swings before the release
	track(m.HumanoidRootPart)
	for _, n in if r15 then { "UpperTorso", "Head", "LeftHand", "RightFoot" } else { "Torso", "Head", "Left Arm", "Right Leg" } do track(m[n]) end
	probe("humanoid", function() return h:GetState().Value, h.FloorMaterial.Value, h.MoveDirection.X, h.MoveDirection.Z, h.Health, if h.Jump then 1 else 0, h.Parent and m.PrimaryPart and m.PrimaryPart.AssemblyMass or 0 end)
	h.StateChanged:Connect(function(_, s) note("state", s.Name, "") end); h.MoveToFinished:Connect(function(ok) note("moved", tostring(ok), "") end)
	h.Running:Connect(function(v) if v == 0 then note("stand", "", "") end end)
	return h, m
end
local function goal(x, y, z) return (O * C(x, y, z)).Position end
for _, r15 in { false, true } do
	local kind = if r15 then "R15 " else "R6 "
	local function people(name, f) stage("humanoid", kind .. name, function() f(function(cf) return person(r15, cf) end) end) end
	people("walks", function(p) floor(nil, 120); local h = p(C(0, 4, 0)); go(function() h:MoveTo(goal(40, 0, 15)) end) end)
	people("walks up stairs and a slope", function(p)
		floor(nil, 120); for i = 1, 6 do F(V(4, i, 10), C(8 + i * 4, i / 2, 0)) end; F(V(20, 1, 10), C(-18, 3, 0) * A(0, 0, -.4))
		local h, g = p(C(0, 4, 0)), p(C(0, 4, 5)); go(function() h:MoveTo(goal(32, 6, 0)); g:MoveTo(goal(-26, 6, 0)) end)
	end)
	people("jumps", function(p) floor(nil, 120); local h = p(C(0, 4, 0)); go(function() h:MoveTo(goal(40, 0, 0)); h.Jump = true end) end)
	people("climbs a truss", function(p)
		floor(nil, 120); F(V(2, 20, 2), C(10, 10, 0), nil, "TrussPart"); F(V(8, 1, 8), C(15, 19.5, 0)); local h = p(C(0, 4, 0)); go(function() h:MoveTo(goal(16, 20, 0)) end)
	end)
	people("swims", function(p)
		workspace.Terrain:FillBlock(O * C(0, -2, 0), V(80, 20, 80), E.Material.Water); floor(nil, 40).Position -= V(0, 15, 0)
		local h = p(C(0, 12, 0)); go(function() h:MoveTo(goal(25, 0, 0)) end)
	end)
	people("sits", function(p) floor(); local s = F(V(4, 1, 4), C(0, .5, 0), nil, "Seat"); local h = p(C(6, 4, 0)); go(function() s:Sit(h) end) end)
	people("falls far and lands", function(p) floor(); p(C(0, 80, 0)) end)
	people("trips and gets up", function(p) floor(); local h = p(C(0, 4, 0)); go(function() h:ChangeState(E.HumanoidStateType.FallingDown) end) end)
	people("PlatformStand and Physics", function(p) floor(nil, 90); local a, b = p(C(-8, 6, 0)), p(C(8, 6, 0)); go(function() a.PlatformStand = true; b:ChangeState(E.HumanoidStateType.Physics) end) end)
	people("dies", function(p) floor(); local h, m = p(C(0, 5, 0)); h.BreakJointsOnDeath = true; go(function() h.Health = 0 end) end)
	people("ragdoll", function(p)
		floor(); local h, m = p(C(0, 14, 0))
		for _, j in m:GetDescendants() do
			if j:IsA("Motor6D") and j.Name ~= "RootJoint" and j.Name ~= "Root" then J("BallSocketConstraint", j.Part0, j.C0, j.Part1, j.C1, { LimitsEnabled = true, UpperAngle = 50 }); j.Enabled = false; j.Part1.CanCollide = true end
		end
		go(function() h:ChangeState(E.HumanoidStateType.Ragdoll) end)
	end)
	people("moves its limbs by an animation", function(p)
		floor(); local h, m = p(C(0, 4, 0)); local s = Instance.new("KeyframeSequence"); s.Loop = true
		for i = 0, 2 do
			local k = make("Keyframe", { Time = i * .5 }, s); local top = make("Pose", { Name = "HumanoidRootPart" }, k)
			local t = make("Pose", { Name = if r15 then "LowerTorso" else "Torso" }, top); if r15 then t = make("Pose", { Name = "UpperTorso" }, t) end
			make("Pose", { Name = if r15 then "LeftUpperArm" else "Left Arm", CFrame = A(0, 0, if i == 1 then -1.5 else 0) }, t)
		end
		for i = 1, 3 do P(V(1, 1, 1), C(-1.5 - i * .8, .5 + i, 0)) end
		local a = make("Animation", { AnimationId = game:GetService("KeyframeSequenceProvider"):RegisterKeyframeSequence(s) }); local track_ = h.Animator:LoadAnimation(a)
		go(function() track_:Play(0) end); probe("track", function() return track_.TimePosition, track_.Length, if track_.IsPlaying then 1 else 0 end)
	end)
	people("holds a tool", function(p)
		floor(nil, 90); local h, m = p(C(0, 4, 0)); local tool = Instance.new("Tool"); tool.Grip = C(0, -1, 0); track(make("Part", { Name = "Handle", Size = V(1, 4, 1), CFrame = O * C(0, 3, 4) }, tool)); tool.Parent = m
		go(function() h:MoveTo(goal(25, 0, 5)) end)
	end)
end
stage("humanoid", "ControllerManager", function()
	floor(nil, 200); F(V(12, 1, 12), C(20, .5, 0)); local a = P(V(2, 2, 1), C(0, 4, 0)); local m = make("Model", { PrimaryPart = nil }); a.Parent = m
	local cm = make("ControllerManager", { RootPart = a, BaseMoveSpeed = 16, FacingDirection = V(1, 0, 0) }, m); local g = make("GroundController", { GroundOffset = 2 }, cm); make("AirController", nil, cm)
	local s = make("ControllerPartSensor", { SensorMode = E.SensorMode.Floor, SearchDistance = 6 }, a); cm.GroundSensor = s; cm.ActiveController = g
	go(function() cm.MovingDirection = V(1, 0, .2) end); probe("sensor", function() local h = s.HitFrame.Position; return h.X, h.Y, h.Z, if s.SensedPart then 1 else 0 end)
end)

local function readout(p)
	local a, m = p.AngularAccelerationToTorque and p:AngularAccelerationToTorque(V(1, 2, 3), V(3, 1, 2)) or V(), p.AssemblyCenterOfMass
	local c = p.CurrentPhysicalProperties
	return { p.Mass, p.AssemblyMass, m.X, m.Y, m.Z, a.X, a.Y, a.Z, c.Density, c.Friction, c.Elasticity }
end

-- builds the stages of `want` (all without it) and leaves every body anchored
local function build(want)
	bodies, owner, probes, probeOwner, starts, frames, held, events, statics = {}, {}, {}, {}, {}, {}, {}, {}, {}
	root, O, now = make("Folder", { Name = "Suite" }, workspace), CFrame.identity, 0
	-- moves 1/256 stud a step sideways, which adds up without rounding, while it falls from far up: its place counts the steps
	clock = P(V(1, 1, 1), C(0, 400000, 0), { Name = "clock" })
	local names, errors = {}, {}
	for i, s in order do
		if want and not table.find(want, s.group) and not table.find(want, s.name) or not want and (s.group == "aero" or s.group == "piles") then continue end
		now = #names + 1; names[now] = { s.group, s.name }
		O = C(s.origin or V((i % WIDE - WIDE / 2) * SPACE, 0, (i // WIDE + 1) * SPACE))
		local ok, e = pcall(s.f) -- a class this engine does not have is told, not hidden
		if not ok then table.insert(errors, { s.name, e }) end
	end
	return names, errors
end
local function release()
	for _, p in held do p.Anchored = false end
	clock.AssemblyLinearVelocity = V(240 / 256, 0, 0)
	for _, f in starts do f() end
	if #game:GetService("Players"):GetPlayers() > 0 then for _, p in held do if p:IsDescendantOf(workspace) and p:CanSetNetworkOwnership() then p:SetNetworkOwner(nil) end end end
end
local W = 18
local function sample(hashes, k, rows)
	local count = #bodies + #probes
	local b = buffer.create(count * W * 4)
	for i, p in bodies do
		local o = (i - 1) * W * 4
		local x, y, z, a, b_, c, d, e, f, g, h, j = p.CFrame:GetComponents()
		local v, w = p.AssemblyLinearVelocity, p.AssemblyAngularVelocity
		buffer.writef32(b, o, x); buffer.writef32(b, o + 4, y); buffer.writef32(b, o + 8, z); buffer.writef32(b, o + 12, a); buffer.writef32(b, o + 16, b_); buffer.writef32(b, o + 20, c)
		buffer.writef32(b, o + 24, d); buffer.writef32(b, o + 28, e); buffer.writef32(b, o + 32, f); buffer.writef32(b, o + 36, g); buffer.writef32(b, o + 40, h); buffer.writef32(b, o + 44, j)
		buffer.writef32(b, o + 48, v.X); buffer.writef32(b, o + 52, v.Y); buffer.writef32(b, o + 56, v.Z); buffer.writef32(b, o + 60, w.X); buffer.writef32(b, o + 64, w.Y); buffer.writef32(b, o + 68, w.Z)
	end
	for i, f in probes do
		for j, x in { f() } do buffer.writef32(b, (#bodies + i - 1) * W * 4 + (j - 1) * 4, x) end
	end
	for i = 0, count - 1 do
		local h = 5381
		for o = i * W * 4, i * W * 4 + W * 4 - 4, 4 do h = bit32.bxor(bit32.lrotate(h, 5), buffer.readu32(b, o)) * 31 % 4294967296 end
		buffer.writeu32(hashes, (k * count + i) * 4, h)
	end
	if rows then table.insert(rows, b) end
	return b
end
local function join(list, each)
	local all = buffer.create(#list * each)
	for i, b in list do buffer.copy(all, (i - 1) * each, b) end
	return all
end
-- prints a text in numbered pieces, which the engine's log keeps on every side; `physics.py` puts them together again
function Suite.tell(s)
	local n = math.ceil(#s / 900)
	for i = 1, n do
		print(`@@{i}/{n} {s:sub((i - 1) * 900 + 1, i * 900)}`)
		if i % 100 == 0 then task.wait() end
	end
	workspace:SetAttribute("Told", true)
end

-- in a test: real frames for `seconds`; `plain` keeps full rows only every 1,152 steps and packs nothing, for a reader without zstd,
-- and ends at the first late frame
function Suite.play(want, seconds, plain)
	local names, errors = build(want)
	task.wait(2)
	local count, cap = #bodies + #probes, seconds * 260
	local hashes, meta, rows, at_ = buffer.create(cap * count * 4), buffer.create(cap * 80), {}, {}
	for i, p in bodies do statics[i] = readout(p) end
	local k, stepped, dt, pre, beat = 0, 0, 0, 0, 0
	local ahead, slipped, clean
	local before = Run.Stepped:Connect(function(t, d) stepped, dt = t, d end)
	-- some of the engine's work is done only every fourth step: released at another point of that rhythm, a tower or a pile falls in another
	-- way. So the release waits for a frame that begins on a multiple of 48 steps. Frames of exactly four steps could miss it for ever,
	-- so each one waited for is made a little longer
	while true do
		Run.Stepped:Wait()
		if math.round(workspace.DistributedGameTime * 240) % 48 == 0 then break end
		local t = os.clock() + math.random() * .008
		repeat until os.clock() > t
	end
	release()
	local c = { before, Run.PreSimulation:Connect(function(d) pre = d end), Run.Heartbeat:Connect(function(d) beat = d end) }
	table.insert(c, Run.PostSimulation:Connect(function(d)
		if k == cap then return end
		local n = clock.Position.X * 256
		local keep = n % (if plain then 1152 else 48) < 6
		sample(hashes, k, if keep then rows else nil); if keep then table.insert(at_, k) end
		for i, x in { n, os.clock(), stepped, dt, pre, d, beat, workspace.DistributedGameTime, workspace:GetServerTimeNow(), workspace:GetRealPhysicsFPS() } do buffer.writef64(meta, k * 80 + (i - 1) * 8, x) end
		local a = math.round(workspace.DistributedGameTime * 240 - n)
		if a == ahead or not ahead then ahead = a; if not slipped then clean = n end else slipped = true end -- an overrun frame skips steps of the bodies
		frames.last = n; k += 1
	end))
	local till = os.clock() + seconds
	repeat task.wait() until os.clock() > till or plain and slipped
	for _, x in c do x:Disconnect() end
	local function pack(b) return if plain then { base64 = buffer.tostring(game:GetService("EncodingService"):Base64Encode(b)) } else b end
	local h, m = buffer.create(k * count * 4), buffer.create(k * 80)
	buffer.copy(h, 0, hashes, 0, k * count * 4); buffer.copy(m, 0, meta, 0, k * 80)
	Suite.tell(Http:JSONEncode({ stages = names, errors = errors, bodies = owner, probes = probeOwner, statics = statics, events = events, meta = pack(m), hashes = pack(h), rows = pack(join(rows, count * W * 4)), at = at_, version = version(), clean = clean, last = frames.last }))
	root:Destroy(); workspace.Terrain:Clear()
end

-- for frames of any length, where no two runs agree: the same stages over and over for `seconds`, each time let go at whatever frame comes.
-- Keeps where every body is at some `times` after that, and for every frame the time it simulated and the length of its steps
function Suite.spread(want, seconds, times)
	local names, errors, turns, when, paces = nil, nil, {}, {}, buffer.create(seconds * 250 * 12)
	local from, game0, frame = os.clock(), workspace.DistributedGameTime, 0
	local stop = from + seconds
	local pace = make("Part", { Name = "Pace", CanCollide = false, CFrame = C(0, 0, -2000) }, workspace) -- falls from rest in every frame
	local each = Run.Heartbeat:Connect(function(d)
		if frame == seconds * 250 then return end
		buffer.writef32(paces, frame * 12, d); buffer.writef32(paces, frame * 12 + 4, pace.Position.Y); buffer.writef32(paces, frame * 12 + 8, pace.AssemblyLinearVelocity.Y); frame += 1
		pace.CFrame, pace.AssemblyLinearVelocity = C(0, 0, -2000), Vector3.zero
	end)
	while os.clock() < stop - times[#times] - 3 do
		names, errors = build(want)
		task.wait(1.5 + math.random() * .1)
		release()
		for _, t in times do
			repeat Run.Heartbeat:Wait() until clock.Position.X * 256 / 240 >= t
			table.insert(when, clock.Position.X * 256 / 240); table.insert(turns, sample(buffer.create((#bodies + #probes) * 4), 0))
		end
		root:Destroy(); workspace.Terrain:Clear(); task.wait(.2)
	end
	each:Disconnect(); pace:Destroy()
	local p = buffer.create(frame * 12); buffer.copy(p, 0, paces, 0, frame * 12)
	Suite.tell(Http:JSONEncode({ stages = names, errors = errors, bodies = owner, probes = probeOwner, times = times, when = when, pace = p, ran = { workspace.DistributedGameTime - game0, os.clock() - from }, rows = join(turns, (#bodies + #probes) * W * 4), version = version() }))
end

return Suite
