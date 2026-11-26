//! 9.2.0 — sorting, grouping and comparing the types PostgreSQL 18.6 orders
//! by a key other than a number, as it does. A bit string, a tuple id, a
//! tsquery and a multirange could not be sorted, and a top-N sort ordered
//! them wrongly; tsquery compared in the wrong order and its `=` counted
//! weights, which PostgreSQL's does not; a line segment, a path and a
//! line had no comparisons, and a join keyed geometric values by their
//! bytes where `=` compares under a tolerance. A geometric type, cid and
//! xid have no ordering and are refused as sort keys, and the geometric
//! types as grouping keys, before any row.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select ('(1,1)'::point = '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point = point
select ('(1,1)'::point <> '(1,1)'::point)::text	false
select ('(1,1)'::point < '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point < point
select ('(1,1)'::point <= '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point <= point
select ('(1,1)'::point > '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point > point
select ('(1,1)'::point >= '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point >= point
select ('[(0,0),(1,1)]'::lseg = '[(0,0),(1,1)]'::lseg)::text	true
select ('[(0,0),(1,1)]'::lseg <> '[(0,0),(1,1)]'::lseg)::text	false
select ('[(0,0),(1,1)]'::lseg < '[(0,0),(1,1)]'::lseg)::text	false
select ('[(0,0),(1,1)]'::lseg <= '[(0,0),(1,1)]'::lseg)::text	true
select ('[(0,0),(1,1)]'::lseg > '[(0,0),(1,1)]'::lseg)::text	false
select ('[(0,0),(1,1)]'::lseg >= '[(0,0),(1,1)]'::lseg)::text	true
select ('(1,1),(0,0)'::box = '(1,1),(0,0)'::box)::text	true
select ('(1,1),(0,0)'::box <> '(1,1),(0,0)'::box)::text	ERROR: 42883: operator does not exist: box <> box
select ('(1,1),(0,0)'::box < '(1,1),(0,0)'::box)::text	false
select ('(1,1),(0,0)'::box <= '(1,1),(0,0)'::box)::text	true
select ('(1,1),(0,0)'::box > '(1,1),(0,0)'::box)::text	false
select ('(1,1),(0,0)'::box >= '(1,1),(0,0)'::box)::text	true
select ('((0,0),(1,1))'::path = '((0,0),(1,1))'::path)::text	true
select ('((0,0),(1,1))'::path <> '((0,0),(1,1))'::path)::text	ERROR: 42883: operator does not exist: path <> path
select ('((0,0),(1,1))'::path < '((0,0),(1,1))'::path)::text	false
select ('((0,0),(1,1))'::path <= '((0,0),(1,1))'::path)::text	true
select ('((0,0),(1,1))'::path > '((0,0),(1,1))'::path)::text	false
select ('((0,0),(1,1))'::path >= '((0,0),(1,1))'::path)::text	true
select ('((0,0),(1,1),(1,0))'::polygon = '((0,0),(1,1),(1,0))'::polygon)::text	ERROR: 42883: operator does not exist: polygon = polygon
select ('((0,0),(1,1),(1,0))'::polygon <> '((0,0),(1,1),(1,0))'::polygon)::text	ERROR: 42883: operator does not exist: polygon <> polygon
select ('((0,0),(1,1),(1,0))'::polygon < '((0,0),(1,1),(1,0))'::polygon)::text	ERROR: 42883: operator does not exist: polygon < polygon
select ('((0,0),(1,1),(1,0))'::polygon <= '((0,0),(1,1),(1,0))'::polygon)::text	ERROR: 42883: operator does not exist: polygon <= polygon
select ('((0,0),(1,1),(1,0))'::polygon > '((0,0),(1,1),(1,0))'::polygon)::text	ERROR: 42883: operator does not exist: polygon > polygon
select ('((0,0),(1,1),(1,0))'::polygon >= '((0,0),(1,1),(1,0))'::polygon)::text	ERROR: 42883: operator does not exist: polygon >= polygon
select ('{1,2,3}'::line = '{1,2,3}'::line)::text	true
select ('{1,2,3}'::line <> '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <> line
select ('{1,2,3}'::line < '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line < line
select ('{1,2,3}'::line <= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <= line
select ('{1,2,3}'::line > '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line > line
select ('{1,2,3}'::line >= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line >= line
select ('<(0,0),1>'::circle = '<(0,0),1>'::circle)::text	true
select ('<(0,0),1>'::circle <> '<(0,0),1>'::circle)::text	false
select ('<(0,0),1>'::circle < '<(0,0),1>'::circle)::text	false
select ('<(0,0),1>'::circle <= '<(0,0),1>'::circle)::text	true
select ('<(0,0),1>'::circle > '<(0,0),1>'::circle)::text	false
select ('<(0,0),1>'::circle >= '<(0,0),1>'::circle)::text	true
select ('1'::cid = '1'::cid)::text	true
select ('1'::cid <> '1'::cid)::text	ERROR: 42883: operator does not exist: cid <> cid
select ('1'::cid < '1'::cid)::text	ERROR: 42883: operator does not exist: cid < cid
select ('1'::cid <= '1'::cid)::text	ERROR: 42883: operator does not exist: cid <= cid
select ('1'::cid > '1'::cid)::text	ERROR: 42883: operator does not exist: cid > cid
select ('1'::cid >= '1'::cid)::text	ERROR: 42883: operator does not exist: cid >= cid
select ('1'::xid = '1'::xid)::text	true
select ('1'::xid <> '1'::xid)::text	false
select ('1'::xid < '1'::xid)::text	ERROR: 42883: operator does not exist: xid < xid
select ('1'::xid <= '1'::xid)::text	ERROR: 42883: operator does not exist: xid <= xid
select ('1'::xid > '1'::xid)::text	ERROR: 42883: operator does not exist: xid > xid
select ('1'::xid >= '1'::xid)::text	ERROR: 42883: operator does not exist: xid >= xid
select ('10:20:'::txid_snapshot = '10:20:'::txid_snapshot)::text	ERROR: 42883: operator does not exist: txid_snapshot = txid_snapshot
select ('10:20:'::txid_snapshot <> '10:20:'::txid_snapshot)::text	ERROR: 42883: operator does not exist: txid_snapshot <> txid_snapshot
select ('10:20:'::txid_snapshot < '10:20:'::txid_snapshot)::text	ERROR: 42883: operator does not exist: txid_snapshot < txid_snapshot
select ('10:20:'::txid_snapshot <= '10:20:'::txid_snapshot)::text	ERROR: 42883: operator does not exist: txid_snapshot <= txid_snapshot
select ('10:20:'::txid_snapshot > '10:20:'::txid_snapshot)::text	ERROR: 42883: operator does not exist: txid_snapshot > txid_snapshot
select ('10:20:'::txid_snapshot >= '10:20:'::txid_snapshot)::text	ERROR: 42883: operator does not exist: txid_snapshot >= txid_snapshot
select ('(1,1)'::point = '(1.0000005,1)'::point)::text, ('(1.0000005,1)'::point = '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point = point
select ('(1,1)'::point <> '(1.0000005,1)'::point)::text, ('(1.0000005,1)'::point <> '(1,1)'::point)::text	false|false
select ('(1,1)'::point < '(1.0000005,1)'::point)::text, ('(1.0000005,1)'::point < '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point < point
select ('(1,1)'::point <= '(1.0000005,1)'::point)::text, ('(1.0000005,1)'::point <= '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point <= point
select ('(1,1)'::point > '(1.0000005,1)'::point)::text, ('(1.0000005,1)'::point > '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point > point
select ('(1,1)'::point >= '(1.0000005,1)'::point)::text, ('(1.0000005,1)'::point >= '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point >= point
select ('(1,1)'::point = '(1.000002,1)'::point)::text, ('(1.000002,1)'::point = '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point = point
select ('(1,1)'::point <> '(1.000002,1)'::point)::text, ('(1.000002,1)'::point <> '(1,1)'::point)::text	true|true
select ('(1,1)'::point < '(1.000002,1)'::point)::text, ('(1.000002,1)'::point < '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point < point
select ('(1,1)'::point <= '(1.000002,1)'::point)::text, ('(1.000002,1)'::point <= '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point <= point
select ('(1,1)'::point > '(1.000002,1)'::point)::text, ('(1.000002,1)'::point > '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point > point
select ('(1,1)'::point >= '(1.000002,1)'::point)::text, ('(1.000002,1)'::point >= '(1,1)'::point)::text	ERROR: 42883: operator does not exist: point >= point
select ('(NaN,1)'::point = '(NaN,1)'::point)::text, ('(NaN,1)'::point = '(NaN,1)'::point)::text	ERROR: 42883: operator does not exist: point = point
select ('(NaN,1)'::point <> '(NaN,1)'::point)::text, ('(NaN,1)'::point <> '(NaN,1)'::point)::text	false|false
select ('(NaN,1)'::point < '(NaN,1)'::point)::text, ('(NaN,1)'::point < '(NaN,1)'::point)::text	ERROR: 42883: operator does not exist: point < point
select ('(NaN,1)'::point <= '(NaN,1)'::point)::text, ('(NaN,1)'::point <= '(NaN,1)'::point)::text	ERROR: 42883: operator does not exist: point <= point
select ('(NaN,1)'::point > '(NaN,1)'::point)::text, ('(NaN,1)'::point > '(NaN,1)'::point)::text	ERROR: 42883: operator does not exist: point > point
select ('(NaN,1)'::point >= '(NaN,1)'::point)::text, ('(NaN,1)'::point >= '(NaN,1)'::point)::text	ERROR: 42883: operator does not exist: point >= point
select ('[(0,0),(1,0)]'::lseg = '[(1,0),(0,0)]'::lseg)::text, ('[(1,0),(0,0)]'::lseg = '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg <> '[(1,0),(0,0)]'::lseg)::text, ('[(1,0),(0,0)]'::lseg <> '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg < '[(1,0),(0,0)]'::lseg)::text, ('[(1,0),(0,0)]'::lseg < '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg <= '[(1,0),(0,0)]'::lseg)::text, ('[(1,0),(0,0)]'::lseg <= '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg > '[(1,0),(0,0)]'::lseg)::text, ('[(1,0),(0,0)]'::lseg > '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg >= '[(1,0),(0,0)]'::lseg)::text, ('[(1,0),(0,0)]'::lseg >= '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg = '[(0,0),(0,1.0000005)]'::lseg)::text, ('[(0,0),(0,1.0000005)]'::lseg = '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg <> '[(0,0),(0,1.0000005)]'::lseg)::text, ('[(0,0),(0,1.0000005)]'::lseg <> '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg < '[(0,0),(0,1.0000005)]'::lseg)::text, ('[(0,0),(0,1.0000005)]'::lseg < '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg <= '[(0,0),(0,1.0000005)]'::lseg)::text, ('[(0,0),(0,1.0000005)]'::lseg <= '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg > '[(0,0),(0,1.0000005)]'::lseg)::text, ('[(0,0),(0,1.0000005)]'::lseg > '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg >= '[(0,0),(0,1.0000005)]'::lseg)::text, ('[(0,0),(0,1.0000005)]'::lseg >= '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg = '[(0,0),(0,1.00001)]'::lseg)::text, ('[(0,0),(0,1.00001)]'::lseg = '[(0,0),(1,0)]'::lseg)::text	false|false
select ('[(0,0),(1,0)]'::lseg <> '[(0,0),(0,1.00001)]'::lseg)::text, ('[(0,0),(0,1.00001)]'::lseg <> '[(0,0),(1,0)]'::lseg)::text	true|true
select ('[(0,0),(1,0)]'::lseg < '[(0,0),(0,1.00001)]'::lseg)::text, ('[(0,0),(0,1.00001)]'::lseg < '[(0,0),(1,0)]'::lseg)::text	true|false
select ('[(0,0),(1,0)]'::lseg <= '[(0,0),(0,1.00001)]'::lseg)::text, ('[(0,0),(0,1.00001)]'::lseg <= '[(0,0),(1,0)]'::lseg)::text	true|false
select ('[(0,0),(1,0)]'::lseg > '[(0,0),(0,1.00001)]'::lseg)::text, ('[(0,0),(0,1.00001)]'::lseg > '[(0,0),(1,0)]'::lseg)::text	false|true
select ('[(0,0),(1,0)]'::lseg >= '[(0,0),(0,1.00001)]'::lseg)::text, ('[(0,0),(0,1.00001)]'::lseg >= '[(0,0),(1,0)]'::lseg)::text	false|true
select ('(1,1),(0,0)'::box = '(1.0000005,1),(0,0)'::box)::text, ('(1.0000005,1),(0,0)'::box = '(1,1),(0,0)'::box)::text	true|true
select ('(1,1),(0,0)'::box <> '(1.0000005,1),(0,0)'::box)::text, ('(1.0000005,1),(0,0)'::box <> '(1,1),(0,0)'::box)::text	ERROR: 42883: operator does not exist: box <> box
select ('(1,1),(0,0)'::box < '(1.0000005,1),(0,0)'::box)::text, ('(1.0000005,1),(0,0)'::box < '(1,1),(0,0)'::box)::text	false|false
select ('(1,1),(0,0)'::box <= '(1.0000005,1),(0,0)'::box)::text, ('(1.0000005,1),(0,0)'::box <= '(1,1),(0,0)'::box)::text	true|true
select ('(1,1),(0,0)'::box > '(1.0000005,1),(0,0)'::box)::text, ('(1.0000005,1),(0,0)'::box > '(1,1),(0,0)'::box)::text	false|false
select ('(1,1),(0,0)'::box >= '(1.0000005,1),(0,0)'::box)::text, ('(1.0000005,1),(0,0)'::box >= '(1,1),(0,0)'::box)::text	true|true
select ('(1,1),(0,0)'::box = '(2,0.5),(0,0)'::box)::text, ('(2,0.5),(0,0)'::box = '(1,1),(0,0)'::box)::text	true|true
select ('(1,1),(0,0)'::box <> '(2,0.5),(0,0)'::box)::text, ('(2,0.5),(0,0)'::box <> '(1,1),(0,0)'::box)::text	ERROR: 42883: operator does not exist: box <> box
select ('(1,1),(0,0)'::box < '(2,0.5),(0,0)'::box)::text, ('(2,0.5),(0,0)'::box < '(1,1),(0,0)'::box)::text	false|false
select ('(1,1),(0,0)'::box <= '(2,0.5),(0,0)'::box)::text, ('(2,0.5),(0,0)'::box <= '(1,1),(0,0)'::box)::text	true|true
select ('(1,1),(0,0)'::box > '(2,0.5),(0,0)'::box)::text, ('(2,0.5),(0,0)'::box > '(1,1),(0,0)'::box)::text	false|false
select ('(1,1),(0,0)'::box >= '(2,0.5),(0,0)'::box)::text, ('(2,0.5),(0,0)'::box >= '(1,1),(0,0)'::box)::text	true|true
select ('(1,1),(0,0)'::box = '(1.00001,1),(0,0)'::box)::text, ('(1.00001,1),(0,0)'::box = '(1,1),(0,0)'::box)::text	false|false
select ('(1,1),(0,0)'::box <> '(1.00001,1),(0,0)'::box)::text, ('(1.00001,1),(0,0)'::box <> '(1,1),(0,0)'::box)::text	ERROR: 42883: operator does not exist: box <> box
select ('(1,1),(0,0)'::box < '(1.00001,1),(0,0)'::box)::text, ('(1.00001,1),(0,0)'::box < '(1,1),(0,0)'::box)::text	true|false
select ('(1,1),(0,0)'::box <= '(1.00001,1),(0,0)'::box)::text, ('(1.00001,1),(0,0)'::box <= '(1,1),(0,0)'::box)::text	true|false
select ('(1,1),(0,0)'::box > '(1.00001,1),(0,0)'::box)::text, ('(1.00001,1),(0,0)'::box > '(1,1),(0,0)'::box)::text	false|true
select ('(1,1),(0,0)'::box >= '(1.00001,1),(0,0)'::box)::text, ('(1.00001,1),(0,0)'::box >= '(1,1),(0,0)'::box)::text	false|true
select ('<(0,0),1>'::circle = '<(5,5),1.0000001>'::circle)::text, ('<(5,5),1.0000001>'::circle = '<(0,0),1>'::circle)::text	true|true
select ('<(0,0),1>'::circle <> '<(5,5),1.0000001>'::circle)::text, ('<(5,5),1.0000001>'::circle <> '<(0,0),1>'::circle)::text	false|false
select ('<(0,0),1>'::circle < '<(5,5),1.0000001>'::circle)::text, ('<(5,5),1.0000001>'::circle < '<(0,0),1>'::circle)::text	false|false
select ('<(0,0),1>'::circle <= '<(5,5),1.0000001>'::circle)::text, ('<(5,5),1.0000001>'::circle <= '<(0,0),1>'::circle)::text	true|true
select ('<(0,0),1>'::circle > '<(5,5),1.0000001>'::circle)::text, ('<(5,5),1.0000001>'::circle > '<(0,0),1>'::circle)::text	false|false
select ('<(0,0),1>'::circle >= '<(5,5),1.0000001>'::circle)::text, ('<(5,5),1.0000001>'::circle >= '<(0,0),1>'::circle)::text	true|true
select ('<(0,0),1>'::circle = '<(0,0),1.001>'::circle)::text, ('<(0,0),1.001>'::circle = '<(0,0),1>'::circle)::text	false|false
select ('<(0,0),1>'::circle <> '<(0,0),1.001>'::circle)::text, ('<(0,0),1.001>'::circle <> '<(0,0),1>'::circle)::text	true|true
select ('<(0,0),1>'::circle < '<(0,0),1.001>'::circle)::text, ('<(0,0),1.001>'::circle < '<(0,0),1>'::circle)::text	true|false
select ('<(0,0),1>'::circle <= '<(0,0),1.001>'::circle)::text, ('<(0,0),1.001>'::circle <= '<(0,0),1>'::circle)::text	true|false
select ('<(0,0),1>'::circle > '<(0,0),1.001>'::circle)::text, ('<(0,0),1.001>'::circle > '<(0,0),1>'::circle)::text	false|true
select ('<(0,0),1>'::circle >= '<(0,0),1.001>'::circle)::text, ('<(0,0),1.001>'::circle >= '<(0,0),1>'::circle)::text	false|true
select ('((0,0),(1,1))'::path = '[(5,5),(6,6)]'::path)::text, ('[(5,5),(6,6)]'::path = '((0,0),(1,1))'::path)::text	true|true
select ('((0,0),(1,1))'::path <> '[(5,5),(6,6)]'::path)::text, ('[(5,5),(6,6)]'::path <> '((0,0),(1,1))'::path)::text	ERROR: 42883: operator does not exist: path <> path
select ('((0,0),(1,1))'::path < '[(5,5),(6,6)]'::path)::text, ('[(5,5),(6,6)]'::path < '((0,0),(1,1))'::path)::text	false|false
select ('((0,0),(1,1))'::path <= '[(5,5),(6,6)]'::path)::text, ('[(5,5),(6,6)]'::path <= '((0,0),(1,1))'::path)::text	true|true
select ('((0,0),(1,1))'::path > '[(5,5),(6,6)]'::path)::text, ('[(5,5),(6,6)]'::path > '((0,0),(1,1))'::path)::text	false|false
select ('((0,0),(1,1))'::path >= '[(5,5),(6,6)]'::path)::text, ('[(5,5),(6,6)]'::path >= '((0,0),(1,1))'::path)::text	true|true
select ('((0,0),(1,1))'::path = '((0,0),(1,1),(2,2))'::path)::text, ('((0,0),(1,1),(2,2))'::path = '((0,0),(1,1))'::path)::text	false|false
select ('((0,0),(1,1))'::path <> '((0,0),(1,1),(2,2))'::path)::text, ('((0,0),(1,1),(2,2))'::path <> '((0,0),(1,1))'::path)::text	ERROR: 42883: operator does not exist: path <> path
select ('((0,0),(1,1))'::path < '((0,0),(1,1),(2,2))'::path)::text, ('((0,0),(1,1),(2,2))'::path < '((0,0),(1,1))'::path)::text	true|false
select ('((0,0),(1,1))'::path <= '((0,0),(1,1),(2,2))'::path)::text, ('((0,0),(1,1),(2,2))'::path <= '((0,0),(1,1))'::path)::text	true|false
select ('((0,0),(1,1))'::path > '((0,0),(1,1),(2,2))'::path)::text, ('((0,0),(1,1),(2,2))'::path > '((0,0),(1,1))'::path)::text	false|true
select ('((0,0),(1,1))'::path >= '((0,0),(1,1),(2,2))'::path)::text, ('((0,0),(1,1),(2,2))'::path >= '((0,0),(1,1))'::path)::text	false|true
select ('{1,2,3}'::line = '{2,4,6}'::line)::text, ('{2,4,6}'::line = '{1,2,3}'::line)::text	true|true
select ('{1,2,3}'::line <> '{2,4,6}'::line)::text, ('{2,4,6}'::line <> '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <> line
select ('{1,2,3}'::line < '{2,4,6}'::line)::text, ('{2,4,6}'::line < '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line < line
select ('{1,2,3}'::line <= '{2,4,6}'::line)::text, ('{2,4,6}'::line <= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <= line
select ('{1,2,3}'::line > '{2,4,6}'::line)::text, ('{2,4,6}'::line > '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line > line
select ('{1,2,3}'::line >= '{2,4,6}'::line)::text, ('{2,4,6}'::line >= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line >= line
select ('{1,2,3}'::line = '{-1,-2,-3}'::line)::text, ('{-1,-2,-3}'::line = '{1,2,3}'::line)::text	true|true
select ('{1,2,3}'::line <> '{-1,-2,-3}'::line)::text, ('{-1,-2,-3}'::line <> '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <> line
select ('{1,2,3}'::line < '{-1,-2,-3}'::line)::text, ('{-1,-2,-3}'::line < '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line < line
select ('{1,2,3}'::line <= '{-1,-2,-3}'::line)::text, ('{-1,-2,-3}'::line <= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <= line
select ('{1,2,3}'::line > '{-1,-2,-3}'::line)::text, ('{-1,-2,-3}'::line > '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line > line
select ('{1,2,3}'::line >= '{-1,-2,-3}'::line)::text, ('{-1,-2,-3}'::line >= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line >= line
select ('{0,1,3}'::line = '{0,2,6.0000001}'::line)::text, ('{0,2,6.0000001}'::line = '{0,1,3}'::line)::text	true|true
select ('{0,1,3}'::line <> '{0,2,6.0000001}'::line)::text, ('{0,2,6.0000001}'::line <> '{0,1,3}'::line)::text	ERROR: 42883: operator does not exist: line <> line
select ('{0,1,3}'::line < '{0,2,6.0000001}'::line)::text, ('{0,2,6.0000001}'::line < '{0,1,3}'::line)::text	ERROR: 42883: operator does not exist: line < line
select ('{0,1,3}'::line <= '{0,2,6.0000001}'::line)::text, ('{0,2,6.0000001}'::line <= '{0,1,3}'::line)::text	ERROR: 42883: operator does not exist: line <= line
select ('{0,1,3}'::line > '{0,2,6.0000001}'::line)::text, ('{0,2,6.0000001}'::line > '{0,1,3}'::line)::text	ERROR: 42883: operator does not exist: line > line
select ('{0,1,3}'::line >= '{0,2,6.0000001}'::line)::text, ('{0,2,6.0000001}'::line >= '{0,1,3}'::line)::text	ERROR: 42883: operator does not exist: line >= line
select ('{1,0,0}'::line = '{1,0,1}'::line)::text, ('{1,0,1}'::line = '{1,0,0}'::line)::text	false|false
select ('{1,0,0}'::line <> '{1,0,1}'::line)::text, ('{1,0,1}'::line <> '{1,0,0}'::line)::text	ERROR: 42883: operator does not exist: line <> line
select ('{1,0,0}'::line < '{1,0,1}'::line)::text, ('{1,0,1}'::line < '{1,0,0}'::line)::text	ERROR: 42883: operator does not exist: line < line
select ('{1,0,0}'::line <= '{1,0,1}'::line)::text, ('{1,0,1}'::line <= '{1,0,0}'::line)::text	ERROR: 42883: operator does not exist: line <= line
select ('{1,0,0}'::line > '{1,0,1}'::line)::text, ('{1,0,1}'::line > '{1,0,0}'::line)::text	ERROR: 42883: operator does not exist: line > line
select ('{1,0,0}'::line >= '{1,0,1}'::line)::text, ('{1,0,1}'::line >= '{1,0,0}'::line)::text	ERROR: 42883: operator does not exist: line >= line
select ('{1,2,3}'::line = '{1,2,3.1}'::line)::text, ('{1,2,3.1}'::line = '{1,2,3}'::line)::text	false|false
select ('{1,2,3}'::line <> '{1,2,3.1}'::line)::text, ('{1,2,3.1}'::line <> '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <> line
select ('{1,2,3}'::line < '{1,2,3.1}'::line)::text, ('{1,2,3.1}'::line < '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line < line
select ('{1,2,3}'::line <= '{1,2,3.1}'::line)::text, ('{1,2,3.1}'::line <= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line <= line
select ('{1,2,3}'::line > '{1,2,3.1}'::line)::text, ('{1,2,3.1}'::line > '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line > line
select ('{1,2,3}'::line >= '{1,2,3.1}'::line)::text, ('{1,2,3.1}'::line >= '{1,2,3}'::line)::text	ERROR: 42883: operator does not exist: line >= line
create table g (p point, l lseg, b box, c circle, pa path, li line, po polygon)	
insert into g values ('(1,1)','[(0,0),(1,1)]','(1,1),(0,0)','<(0,0),1>','((0,0),(1,1))','{1,2,3}','((0,0),(1,1),(1,0))'),('(2,2)','[(0,0),(1,1.0000001)]','(2,0.5),(0,0)','<(5,5),1>','[(3,3),(4,4)]','{2,4,6}','((0,0),(2,2),(2,0))')	
select count(*) from g a join g b on a.l = b.l	4
select count(*) from g a, g b where a.l = b.l	4
select count(*) from g a, g b where a.l < b.l	0
select count(*) from g a join g b on a.b = b.b	4
select count(*) from g a, g b where a.b = b.b	4
select count(*) from g a, g b where a.b < b.b	0
select count(*) from g a join g b on a.c = b.c	4
select count(*) from g a, g b where a.c = b.c	4
select count(*) from g a, g b where a.c < b.c	0
select count(*) from g a join g b on a.pa = b.pa	4
select count(*) from g a, g b where a.pa = b.pa	4
select count(*) from g a, g b where a.pa < b.pa	0
select count(*) from g a join g b on a.li = b.li	4
select count(*) from g a, g b where a.li = b.li	4
select count(*) from g a, g b where a.li < b.li	ERROR: 42883: operator does not exist: line < line
select count(*) from g a join g b on a.p = b.p	ERROR: 42883: operator does not exist: point = point
select count(*) from g a join g b on a.po = b.po	ERROR: 42883: operator does not exist: polygon = polygon
select count(*) from g a, g b where a.p <> b.p	2
select p::text from g order by p	(1,1)\n(2,2)
select count(distinct p) from g	ERROR: 42883: could not identify an equality operator for type point
select count(*) from (select p from g group by p) s	ERROR: 42883: could not identify an equality operator for type point
select count(*) from (select p from g union select p from g) s	ERROR: 42883: could not identify an equality operator for type point
select l::text from g order by l	[(0,0),(1,1)]\n[(0,0),(1,1.0000001)]
select count(distinct l) from g	ERROR: 42883: could not identify an equality operator for type lseg
select count(*) from (select l from g group by l) s	ERROR: 42883: could not identify an equality operator for type lseg
select count(*) from (select l from g union select l from g) s	ERROR: 42883: could not identify an equality operator for type lseg
select b::text from g order by b	(1,1),(0,0)\n(2,0.5),(0,0)
select count(distinct b) from g	ERROR: 42883: could not identify an equality operator for type box
select count(*) from (select b from g group by b) s	ERROR: 42883: could not identify an equality operator for type box
select count(*) from (select b from g union select b from g) s	ERROR: 42883: could not identify an equality operator for type box
select c::text from g order by c	<(0,0),1>\n<(5,5),1>
select count(distinct c) from g	ERROR: 42883: could not identify an equality operator for type circle
select count(*) from (select c from g group by c) s	ERROR: 42883: could not identify an equality operator for type circle
select count(*) from (select c from g union select c from g) s	ERROR: 42883: could not identify an equality operator for type circle
select pa::text from g order by pa	((0,0),(1,1))\n[(3,3),(4,4)]
select count(distinct pa) from g	ERROR: 42883: could not identify an equality operator for type path
select count(*) from (select pa from g group by pa) s	ERROR: 42883: could not identify an equality operator for type path
select count(*) from (select pa from g union select pa from g) s	ERROR: 42883: could not identify an equality operator for type path
select li::text from g order by li	{1,2,3}\n{2,4,6}
select count(distinct li) from g	ERROR: 42883: could not identify an equality operator for type line
select count(*) from (select li from g group by li) s	ERROR: 42883: could not identify an equality operator for type line
select count(*) from (select li from g union select li from g) s	ERROR: 42883: could not identify an equality operator for type line
select po::text from g order by po	((0,0),(1,1),(1,0))\n((0,0),(2,2),(2,0))
select count(distinct po) from g	ERROR: 42883: could not identify an equality operator for type polygon
select count(*) from (select po from g group by po) s	ERROR: 42883: could not identify an equality operator for type polygon
select count(*) from (select po from g union select po from g) s	ERROR: 42883: could not identify an equality operator for type polygon
create table k (c cid, x xid, s txid_snapshot)	
insert into k values ('1','1','10:20:'),('2','2','10:20:')	
select c::text from k order by c	1\n2
select x::text from k order by x	1\n2
select count(distinct c), count(distinct x) from k	ERROR: 42883: could not identify an ordering operator for type cid\nDETAIL: Aggregates with DISTINCT must be able to sort their inputs.
select count(*) from k a join k b on a.s = b.s	ERROR: 42883: operator does not exist: txid_snapshot = txid_snapshot
create table o_bit3 (x bit(3))	
insert into o_bit3 values ('101'),('010'),('110'),('000'),('011'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_bit3 order by x	<000>\n<010>\n<011>\n<101>\n<110>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_bit3	110 ; 101 ; 011 ; 010 ; 000
select coalesce('<' || x::text || '>', '-') as y from o_bit3 order by x desc limit 3	-\n<110>\n<101>
select '<' || x::text || '>' as y from (values ('101'::bit(3)),('010'::bit(3)),('110'::bit(3)),('000'::bit(3)),('011'::bit(3))) s(x) order by s.x	<000>\n<010>\n<011>\n<101>\n<110>
create table o_varbit (x varbit)	
insert into o_varbit values ('1'),('10'),('011'),(''),('0'),('00'),('111111111'),('11111111'),('100000000'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_varbit order by x	<>\n<0>\n<00>\n<011>\n<1>\n<10>\n<100000000>\n<11111111>\n<111111111>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_varbit	111111111 ; 11111111 ; 100000000 ; 10 ; 1 ; 011 ; 00 ; 0 ; 
select coalesce('<' || x::text || '>', '-') as y from o_varbit order by x desc limit 3	-\n<111111111>\n<11111111>
select '<' || x::text || '>' as y from (values ('1'::varbit),('10'::varbit),('011'::varbit),(''::varbit),('0'::varbit),('00'::varbit),('111111111'::varbit),('11111111'::varbit),('100000000'::varbit)) s(x) order by s.x	<>\n<0>\n<00>\n<011>\n<1>\n<10>\n<100000000>\n<11111111>\n<111111111>
create table o_tid (x tid)	
insert into o_tid values ('(1,1)'),('(0,5)'),('(0,10)'),('(2,0)'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_tid order by x	<(0,5)>\n<(0,10)>\n<(1,1)>\n<(2,0)>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_tid	(2,0) ; (1,1) ; (0,10) ; (0,5)
select coalesce('<' || x::text || '>', '-') as y from o_tid order by x desc limit 3	-\n<(2,0)>\n<(1,1)>
select '<' || x::text || '>' as y from (values ('(1,1)'::tid),('(0,5)'::tid),('(0,10)'::tid),('(2,0)'::tid)) s(x) order by s.x	<(0,5)>\n<(0,10)>\n<(1,1)>\n<(2,0)>
create table o_tsquery (x tsquery)	
insert into o_tsquery values ('b'),('c'),('a & b'),('a | b'),('!a'),('a <-> b'),('a <2> b'),('b & a'),('abc'),('ab'),('a:*'),('a:B'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_tsquery order by x	<'a':*>\n<'a':B>\n<'c'>\n<'b'>\n<'ab'>\n<'abc'>\n<!'a'>\n<'a' <2> 'b'>\n<'a' <-> 'b'>\n<'a' | 'b'>\n<'b' & 'a'>\n<'a' & 'b'>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_tsquery	'a' & 'b' ; 'b' & 'a' ; 'a' | 'b' ; 'a' <-> 'b' ; 'a' <2> 'b' ; !'a' ; 'abc' ; 'ab' ; 'b' ; 'c' ; 'a':* ; 'a':B
select coalesce('<' || x::text || '>', '-') as y from o_tsquery order by x desc limit 3	-\n<'a' & 'b'>\n<'b' & 'a'>
select '<' || x::text || '>' as y from (values ('b'::tsquery),('c'::tsquery),('a & b'::tsquery),('a | b'::tsquery),('!a'::tsquery),('a <-> b'::tsquery),('a <2> b'::tsquery),('b & a'::tsquery),('abc'::tsquery),('ab'::tsquery),('a:*'::tsquery),('a:B'::tsquery)) s(x) order by s.x	<'a':*>\n<'a':B>\n<'c'>\n<'b'>\n<'ab'>\n<'abc'>\n<!'a'>\n<'a' <2> 'b'>\n<'a' <-> 'b'>\n<'a' | 'b'>\n<'b' & 'a'>\n<'a' & 'b'>
create table o_int4multirange (x int4multirange)	
insert into o_int4multirange values ('{[2,3)}'),('{[1,2)}'),('{[1,2),[5,6)}'),('{}'),('{[1,3)}'),('{(,5)}'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_int4multirange order by x	<{}>\n<{(,5)}>\n<{[1,2)}>\n<{[1,2),[5,6)}>\n<{[1,3)}>\n<{[2,3)}>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_int4multirange	{[2,3)} ; {[1,3)} ; {[1,2),[5,6)} ; {[1,2)} ; {(,5)} ; {}
select coalesce('<' || x::text || '>', '-') as y from o_int4multirange order by x desc limit 3	-\n<{[2,3)}>\n<{[1,3)}>
select '<' || x::text || '>' as y from (values ('{[2,3)}'::int4multirange),('{[1,2)}'::int4multirange),('{[1,2),[5,6)}'::int4multirange),('{}'::int4multirange),('{[1,3)}'::int4multirange),('{(,5)}'::int4multirange)) s(x) order by s.x	<{}>\n<{(,5)}>\n<{[1,2)}>\n<{[1,2),[5,6)}>\n<{[1,3)}>\n<{[2,3)}>
create table o_oidvector (x oidvector)	
insert into o_oidvector values ('2'),('1 2'),('3 1'),(''),('1 3'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_oidvector order by x	<>\n<2>\n<1 2>\n<1 3>\n<3 1>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_oidvector	3 1 ; 1 3 ; 1 2 ; 2 ; 
select coalesce('<' || x::text || '>', '-') as y from o_oidvector order by x desc limit 3	-\n<3 1>\n<1 3>
select '<' || x::text || '>' as y from (values ('2'::oidvector),('1 2'::oidvector),('3 1'::oidvector),(''::oidvector),('1 3'::oidvector)) s(x) order by s.x	<>\n<2>\n<1 2>\n<1 3>\n<3 1>
create table o_datemultirange (x datemultirange)	
insert into o_datemultirange values ('{[2024-01-01,2024-02-01)}'),('{}'),(null)	
select coalesce('<' || x::text || '>', '-') as y from o_datemultirange order by x	<{}>\n<{[2024-01-01,2024-02-01)}>\n-
select string_agg(x::text, ' ; ' order by x desc nulls first) from o_datemultirange	{[2024-01-01,2024-02-01)} ; {}
select coalesce('<' || x::text || '>', '-') as y from o_datemultirange order by x desc limit 3	-\n<{[2024-01-01,2024-02-01)}>\n<{}>
select '<' || x::text || '>' as y from (values ('{[2024-01-01,2024-02-01)}'::datemultirange),('{}'::datemultirange)) s(x) order by s.x	<{}>\n<{[2024-01-01,2024-02-01)}>
select string_agg(case when x.q < y.q then '<' when x.q = y.q then '=' else '>' end, '' order by y.i) from (values ('b'::tsquery, 0),('c'::tsquery, 1),('a & b'::tsquery, 2),('a | b'::tsquery, 3),('!a'::tsquery, 4),('a <-> b'::tsquery, 5),('a <2> b'::tsquery, 6),('b & a'::tsquery, 7),('abc'::tsquery, 8),('ab'::tsquery, 9),('a:*'::tsquery, 10),('a:B'::tsquery, 11),('a'::tsquery, 12),('a:A'::tsquery, 13),('a:*B'::tsquery, 14)) x(q,i), (values ('b'::tsquery, 0),('c'::tsquery, 1),('a & b'::tsquery, 2),('a | b'::tsquery, 3),('!a'::tsquery, 4),('a <-> b'::tsquery, 5),('a <2> b'::tsquery, 6),('b & a'::tsquery, 7),('abc'::tsquery, 8),('ab'::tsquery, 9),('a:*'::tsquery, 10),('a:B'::tsquery, 11),('a'::tsquery, 12),('a:A'::tsquery, 13),('a:*B'::tsquery, 14)) y(q,i) group by x.i order by x.i	=><<<<<<<<>>>>>\n<=<<<<<<<<>>>>>\n>>=>>>>>>>>>>>>\n>><=>>><>>>>>>>\n>><<=<<<>>>>>>>\n>><<>=><>>>>>>>\n>><<><=<>>>>>>>\n>><>>>>=>>>>>>>\n>><<<<<<=>>>>>>\n>><<<<<<<=>>>>>\n<<<<<<<<<<=====\n<<<<<<<<<<=====\n<<<<<<<<<<=====\n<<<<<<<<<<=====\n<<<<<<<<<<=====
select string_agg(q::text, ' ' order by q) from (values ('a'::tsquery),('b'::tsquery),('c'::tsquery),('d'::tsquery),('e'::tsquery),('f'::tsquery),('g'::tsquery),('h'::tsquery),('i'::tsquery),('j'::tsquery),('k'::tsquery),('l'::tsquery),('m'::tsquery),('n'::tsquery),('o'::tsquery),('p'::tsquery),('q'::tsquery),('r'::tsquery),('s'::tsquery),('t'::tsquery),('u'::tsquery),('v'::tsquery),('w'::tsquery),('x'::tsquery),('y'::tsquery),('z'::tsquery),('0'::tsquery),('1'::tsquery),('2'::tsquery),('3'::tsquery),('4'::tsquery),('5'::tsquery),('6'::tsquery),('7'::tsquery),('8'::tsquery),('9'::tsquery)) s(q)	'p' '1' '5' 't' 'x' '9' 'h' 'l' 'd' 'm' 'i' 'a' 'e' 'u' '4' '0' 'q' '8' 'y' 'g' 'c' 'k' 'o' '2' 's' 'w' '6' 'z' '7' 'v' 'r' '3' 'b' 'f' 'n' 'j'
select ('x & !y'::tsquery < '!x & y'::tsquery)::text, ('x & !y'::tsquery = '!x & y'::tsquery)::text, ('x & !y'::tsquery > '!x & y'::tsquery)::text	true|false|false
select ('a & b'::tsquery < 'a & bc'::tsquery)::text, ('a & b'::tsquery = 'a & bc'::tsquery)::text, ('a & b'::tsquery > 'a & bc'::tsquery)::text	true|false|false
select ('a & bc'::tsquery < 'ab & c'::tsquery)::text, ('a & bc'::tsquery = 'ab & c'::tsquery)::text, ('a & bc'::tsquery > 'ab & c'::tsquery)::text	true|false|false
select ('a | b'::tsquery < 'b | a'::tsquery)::text, ('a | b'::tsquery = 'b | a'::tsquery)::text, ('a | b'::tsquery > 'b | a'::tsquery)::text	false|false|true
select ('!a'::tsquery < '!b'::tsquery)::text, ('!a'::tsquery = '!b'::tsquery)::text, ('!a'::tsquery > '!b'::tsquery)::text	true|false|false
select ('a & b & c'::tsquery < 'a & (b & c)'::tsquery)::text, ('a & b & c'::tsquery = 'a & (b & c)'::tsquery)::text, ('a & b & c'::tsquery > 'a & (b & c)'::tsquery)::text	false|false|true
select ('(a & b) | c'::tsquery < 'a & (b | c)'::tsquery)::text, ('(a & b) | c'::tsquery = 'a & (b | c)'::tsquery)::text, ('(a & b) | c'::tsquery > 'a & (b | c)'::tsquery)::text	true|false|false
select ('a <-> b'::tsquery < 'b <-> a'::tsquery)::text, ('a <-> b'::tsquery = 'b <-> a'::tsquery)::text, ('a <-> b'::tsquery > 'b <-> a'::tsquery)::text	false|false|true
select ('ab'::tsquery < 'ba'::tsquery)::text, ('ab'::tsquery = 'ba'::tsquery)::text, ('ab'::tsquery > 'ba'::tsquery)::text	true|false|false
create table q (x tsquery, n int)	
insert into q values ('a:B',1),('a:*',2),('a',3),('b & a',4),('a & b',5),('a:A & b',6)	
select count(distinct x) from q	3
select x::text as y, count(*) from q group by x order by x	'a':B|3\n'b' & 'a'|1\n'a' & 'b'|2
select count(*) from q a join q b on a.x = b.x	14
select count(*) from q a, q b where a.x = b.x	14
select count(*) from q where x in ('a', 'a & b')	5
select count(*) from (select x from q union select x from q) s	3
select count(*) from q where x = 'a:C'	3
select max(x)::text, min(x)::text from q	ERROR: 42883: function max(tsquery) does not exist
select array_agg(n order by x, n) from q	{1,2,3,4,5,6}
create table w (p point, c cid, x xid, a aclitem, j json)	
insert into w values ('(1,1)','1','1','=r/bench','1')	
select count(distinct p) from w	ERROR: 42883: could not identify an equality operator for type point
select count(*) over (partition by p) from w	ERROR: 42883: could not identify an equality operator for type point
select count(*) over (order by p) from w	ERROR: 42883: could not identify an ordering operator for type point
select count(*) over (partition by p order by p) from w	ERROR: 42883: could not identify an ordering operator for type point
select count(distinct c) from w	ERROR: 42883: could not identify an ordering operator for type cid\nDETAIL: Aggregates with DISTINCT must be able to sort their inputs.
select count(*) over (partition by c) from w	ERROR: 0A000: could not implement window PARTITION BY\nDETAIL: Window partitioning columns must be of sortable datatypes.
select count(*) over (order by c) from w	ERROR: 42883: could not identify an ordering operator for type cid
select count(*) over (partition by c order by c) from w	ERROR: 42883: could not identify an ordering operator for type cid
select count(distinct x) from w	ERROR: 42883: could not identify an ordering operator for type xid\nDETAIL: Aggregates with DISTINCT must be able to sort their inputs.
select count(*) over (partition by x) from w	ERROR: 0A000: could not implement window PARTITION BY\nDETAIL: Window partitioning columns must be of sortable datatypes.
select count(*) over (order by x) from w	ERROR: 42883: could not identify an ordering operator for type xid
select count(*) over (partition by x order by x) from w	ERROR: 42883: could not identify an ordering operator for type xid
select count(distinct a) from w	ERROR: 42883: could not identify an ordering operator for type aclitem\nDETAIL: Aggregates with DISTINCT must be able to sort their inputs.
select count(*) over (partition by a) from w	ERROR: 0A000: could not implement window PARTITION BY\nDETAIL: Window partitioning columns must be of sortable datatypes.
select count(*) over (order by a) from w	ERROR: 42883: could not identify an ordering operator for type aclitem
select count(*) over (partition by a order by a) from w	ERROR: 42883: could not identify an ordering operator for type aclitem
select count(distinct j) from w	ERROR: 42883: could not identify an equality operator for type json
select count(*) over (partition by j) from w	ERROR: 42883: could not identify an equality operator for type json
select count(*) over (order by j) from w	ERROR: 42883: could not identify an ordering operator for type json
select count(*) over (partition by j order by j) from w	ERROR: 42883: could not identify an ordering operator for type json
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn more_types_sort_group_and_compare_as_postgres_does() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
