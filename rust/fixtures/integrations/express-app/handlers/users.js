function listUsers(req, res) {
  return res.json([]);
}
function createUser(req, res) {
  return res.status(201).json({});
}
function getUser(req, res) {
  return res.json({ id: req.params.id });
}
module.exports = { listUsers, createUser, getUser };
