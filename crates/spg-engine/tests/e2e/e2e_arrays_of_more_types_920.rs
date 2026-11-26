//! 9.2.0 — arrays of the geometric types, pg_lsn, xid, cid, tid, tsvector
//! and tsquery, which SPG could not declare; `box[]` apart by `;` as in
//! PostgreSQL 18.6; and the type of `ARRAY[…]` and `array_agg` over a
//! smallint, a varchar, a json, a jsonb, a bit string, an oid, a range or
//! one of those, which SPG answered as integer[], text[] or bigint[].

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table ac_int2 (a int2[])	
insert into ac_int2 values (null)	
select pg_typeof(a) from ac_int2	smallint[]
create table ac_varchar (a varchar[])	
insert into ac_varchar values (null)	
select pg_typeof(a) from ac_varchar	character varying[]
create table ac_json (a json[])	
insert into ac_json values (null)	
select pg_typeof(a) from ac_json	json[]
create table ac_jsonb (a jsonb[])	
insert into ac_jsonb values (null)	
select pg_typeof(a) from ac_jsonb	jsonb[]
create table ac_bit3 (a bit(3)[])	
insert into ac_bit3 values (null)	
select pg_typeof(a) from ac_bit3	bit[]
create table ac_varbit (a varbit[])	
insert into ac_varbit values (null)	
select pg_typeof(a) from ac_varbit	bit varying[]
create table ac_oid (a oid[])	
insert into ac_oid values (null)	
select pg_typeof(a) from ac_oid	oid[]
create table ac_int4range (a int4range[])	
insert into ac_int4range values (null)	
select pg_typeof(a) from ac_int4range	int4range[]
create table ac_int4multirange (a int4multirange[])	
insert into ac_int4multirange values (null)	
select pg_typeof(a) from ac_int4multirange	int4multirange[]
create table ac_point (a point[])	
insert into ac_point values (null)	
select pg_typeof(a) from ac_point	point[]
create table ac_lseg (a lseg[])	
insert into ac_lseg values (null)	
select pg_typeof(a) from ac_lseg	lseg[]
create table ac_path (a path[])	
insert into ac_path values (null)	
select pg_typeof(a) from ac_path	path[]
create table ac_box (a box[])	
insert into ac_box values (null)	
select pg_typeof(a) from ac_box	box[]
create table ac_polygon (a polygon[])	
insert into ac_polygon values (null)	
select pg_typeof(a) from ac_polygon	polygon[]
create table ac_line (a line[])	
insert into ac_line values (null)	
select pg_typeof(a) from ac_line	line[]
create table ac_circle (a circle[])	
insert into ac_circle values (null)	
select pg_typeof(a) from ac_circle	circle[]
create table ac_pglsn (a pg_lsn[])	
insert into ac_pglsn values (null)	
select pg_typeof(a) from ac_pglsn	pg_lsn[]
create table ac_xid (a xid[])	
insert into ac_xid values (null)	
select pg_typeof(a) from ac_xid	xid[]
create table ac_tid (a tid[])	
insert into ac_tid values (null)	
select pg_typeof(a) from ac_tid	tid[]
create table ac_tsvector (a tsvector[])	
insert into ac_tsvector values (null)	
select pg_typeof(a) from ac_tsvector	tsvector[]
create table ac_tsquery (a tsquery[])	
insert into ac_tsquery values (null)	
select pg_typeof(a) from ac_tsquery	tsquery[]
create table ac_money (a money[])	
insert into ac_money values (null)	
select pg_typeof(a) from ac_money	money[]
create table ac_inet (a inet[])	
insert into ac_inet values (null)	
select pg_typeof(a) from ac_inet	inet[]
create table ac_xml (a xml[])	
insert into ac_xml values (null)	
select pg_typeof(a) from ac_xml	xml[]
create table ac_regclass (a regclass[])	
insert into ac_regclass values (null)	
select pg_typeof(a) from ac_regclass	regclass[]
create table ac_cid (a cid[])	
insert into ac_cid values (null)	
select pg_typeof(a) from ac_cid	cid[]
create table av_point (a point[])	
insert into av_point values ('{"(1,2)","(3.5,-4)",NULL}'), (array['(1,2)'::point]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_point	{"(1,2)","(3.5,-4)",NULL}|(1,2)|f|point|3|3\n{"(1,2)"}|(1,2)|t|point|1|1\n{}||t|point||0
select '{"(1,2)","(3.5,-4)",NULL}'::point[], pg_typeof('{"(1,2)","(3.5,-4)",NULL}'::point[]), array['(1,2)'::point, '(3.5,-4)'::point], pg_typeof(array['(1,2)'::point])	{"(1,2)","(3.5,-4)",NULL}|point[]|{"(1,2)","(3.5,-4)"}|point[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('(1,2)'::point), ('(3.5,-4)'::point)) v(x)	{"(1,2)","(3.5,-4)"}|point[]
select array_to_string(a, ';'), array_dims(a) from av_point	(1,2);(3.5,-4)|[1:3]\n(1,2)|[1:1]\n|
create table av_lseg (a lseg[])	
insert into av_lseg values ('{"[(1,2),(3,4)]","[(0,0),(1,1)]",NULL}'), (array['[(1,2),(3,4)]'::lseg]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_lseg	{"[(1,2),(3,4)]","[(0,0),(1,1)]",NULL}|[(1,2),(3,4)]|f|lseg|3|3\n{"[(1,2),(3,4)]"}|[(1,2),(3,4)]|t|lseg|1|1\n{}||t|lseg||0
select '{"[(1,2),(3,4)]","[(0,0),(1,1)]",NULL}'::lseg[], pg_typeof('{"[(1,2),(3,4)]","[(0,0),(1,1)]",NULL}'::lseg[]), array['[(1,2),(3,4)]'::lseg, '[(0,0),(1,1)]'::lseg], pg_typeof(array['[(1,2),(3,4)]'::lseg])	{"[(1,2),(3,4)]","[(0,0),(1,1)]",NULL}|lseg[]|{"[(1,2),(3,4)]","[(0,0),(1,1)]"}|lseg[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('[(1,2),(3,4)]'::lseg), ('[(0,0),(1,1)]'::lseg)) v(x)	{"[(1,2),(3,4)]","[(0,0),(1,1)]"}|lseg[]
select array_to_string(a, ';'), array_dims(a) from av_lseg	[(1,2),(3,4)];[(0,0),(1,1)]|[1:3]\n[(1,2),(3,4)]|[1:1]\n|
create table av_path (a path[])	
insert into av_path values ('{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]",NULL}'), (array['((1,2),(3,4))'::path]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_path	{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]",NULL}|((1,2),(3,4))|f|path|3|3\n{"((1,2),(3,4))"}|((1,2),(3,4))|t|path|1|1\n{}||t|path||0
select '{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]",NULL}'::path[], pg_typeof('{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]",NULL}'::path[]), array['((1,2),(3,4))'::path, '[(0,0),(1,1),(2,0)]'::path], pg_typeof(array['((1,2),(3,4))'::path])	{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]",NULL}|path[]|{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]"}|path[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('((1,2),(3,4))'::path), ('[(0,0),(1,1),(2,0)]'::path)) v(x)	{"((1,2),(3,4))","[(0,0),(1,1),(2,0)]"}|path[]
select array_to_string(a, ';'), array_dims(a) from av_path	((1,2),(3,4));[(0,0),(1,1),(2,0)]|[1:3]\n((1,2),(3,4))|[1:1]\n|
create table av_box (a box[])	
insert into av_box values ('{"(3,4),(1,2)","(1,1),(0,0)",NULL}'), (array['(3,4),(1,2)'::box]), ('{}')	ERROR: 22P02: malformed array literal: "{"(3,4),(1,2)","(1,1),(0,0)",NULL}"\nDETAIL: Incorrectly quoted array element.
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_box	
select '{"(3,4),(1,2)","(1,1),(0,0)",NULL}'::box[], pg_typeof('{"(3,4),(1,2)","(1,1),(0,0)",NULL}'::box[]), array['(3,4),(1,2)'::box, '(1,1),(0,0)'::box], pg_typeof(array['(3,4),(1,2)'::box])	ERROR: 22P02: malformed array literal: "{"(3,4),(1,2)","(1,1),(0,0)",NULL}"\nDETAIL: Incorrectly quoted array element.
select array_agg(x), pg_typeof(array_agg(x)) from (values ('(3,4),(1,2)'::box), ('(1,1),(0,0)'::box)) v(x)	{(3,4),(1,2);(1,1),(0,0)}|box[]
select array_to_string(a, ';'), array_dims(a) from av_box	
create table av_polygon (a polygon[])	
insert into av_polygon values ('{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))",NULL}'), (array['((0,0),(1,1),(1,0))'::polygon]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_polygon	{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))",NULL}|((0,0),(1,1),(1,0))|f|polygon|3|3\n{"((0,0),(1,1),(1,0))"}|((0,0),(1,1),(1,0))|t|polygon|1|1\n{}||t|polygon||0
select '{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))",NULL}'::polygon[], pg_typeof('{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))",NULL}'::polygon[]), array['((0,0),(1,1),(1,0))'::polygon, '((1,2),(3,4),(5,6))'::polygon], pg_typeof(array['((0,0),(1,1),(1,0))'::polygon])	{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))",NULL}|polygon[]|{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))"}|polygon[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('((0,0),(1,1),(1,0))'::polygon), ('((1,2),(3,4),(5,6))'::polygon)) v(x)	{"((0,0),(1,1),(1,0))","((1,2),(3,4),(5,6))"}|polygon[]
select array_to_string(a, ';'), array_dims(a) from av_polygon	((0,0),(1,1),(1,0));((1,2),(3,4),(5,6))|[1:3]\n((0,0),(1,1),(1,0))|[1:1]\n|
create table av_line (a line[])	
insert into av_line values ('{"{1,2,3}","{1,-1,0}",NULL}'), (array['{1,2,3}'::line]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_line	{"{1,2,3}","{1,-1,0}",NULL}|{1,2,3}|f|line|3|3\n{"{1,2,3}"}|{1,2,3}|t|line|1|1\n{}||t|line||0
select '{"{1,2,3}","{1,-1,0}",NULL}'::line[], pg_typeof('{"{1,2,3}","{1,-1,0}",NULL}'::line[]), array['{1,2,3}'::line, '{1,-1,0}'::line], pg_typeof(array['{1,2,3}'::line])	{"{1,2,3}","{1,-1,0}",NULL}|line[]|{"{1,2,3}","{1,-1,0}"}|line[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('{1,2,3}'::line), ('{1,-1,0}'::line)) v(x)	{"{1,2,3}","{1,-1,0}"}|line[]
select array_to_string(a, ';'), array_dims(a) from av_line	{1,2,3};{1,-1,0}|[1:3]\n{1,2,3}|[1:1]\n|
create table av_circle (a circle[])	
insert into av_circle values ('{"<(1,2),3>","<(0,0),1.5>",NULL}'), (array['<(1,2),3>'::circle]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_circle	{"<(1,2),3>","<(0,0),1.5>",NULL}|<(1,2),3>|f|circle|3|3\n{"<(1,2),3>"}|<(1,2),3>|t|circle|1|1\n{}||t|circle||0
select '{"<(1,2),3>","<(0,0),1.5>",NULL}'::circle[], pg_typeof('{"<(1,2),3>","<(0,0),1.5>",NULL}'::circle[]), array['<(1,2),3>'::circle, '<(0,0),1.5>'::circle], pg_typeof(array['<(1,2),3>'::circle])	{"<(1,2),3>","<(0,0),1.5>",NULL}|circle[]|{"<(1,2),3>","<(0,0),1.5>"}|circle[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('<(1,2),3>'::circle), ('<(0,0),1.5>'::circle)) v(x)	{"<(1,2),3>","<(0,0),1.5>"}|circle[]
select array_to_string(a, ';'), array_dims(a) from av_circle	<(1,2),3>;<(0,0),1.5>|[1:3]\n<(1,2),3>|[1:1]\n|
create table av_pglsn (a pg_lsn[])	
insert into av_pglsn values ('{"1/2A","0/0",NULL}'), (array['1/2A'::pg_lsn]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_pglsn	{1/2A,0/0,NULL}|1/2A|f|pg_lsn|3|3\n{1/2A}|1/2A|t|pg_lsn|1|1\n{}||t|pg_lsn||0
select '{"1/2A","0/0",NULL}'::pg_lsn[], pg_typeof('{"1/2A","0/0",NULL}'::pg_lsn[]), array['1/2A'::pg_lsn, '0/0'::pg_lsn], pg_typeof(array['1/2A'::pg_lsn])	{1/2A,0/0,NULL}|pg_lsn[]|{1/2A,0/0}|pg_lsn[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('1/2A'::pg_lsn), ('0/0'::pg_lsn)) v(x)	{1/2A,0/0}|pg_lsn[]
select array_to_string(a, ';'), array_dims(a) from av_pglsn	1/2A;0/0|[1:3]\n1/2A|[1:1]\n|
create table av_xid (a xid[])	
insert into av_xid values ('{"5","4294967295",NULL}'), (array['5'::xid]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_xid	{5,4294967295,NULL}|5|f|xid|3|3\n{5}|5|t|xid|1|1\n{}||t|xid||0
select '{"5","4294967295",NULL}'::xid[], pg_typeof('{"5","4294967295",NULL}'::xid[]), array['5'::xid, '4294967295'::xid], pg_typeof(array['5'::xid])	{5,4294967295,NULL}|xid[]|{5,4294967295}|xid[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('5'::xid), ('4294967295'::xid)) v(x)	{5,4294967295}|xid[]
select array_to_string(a, ';'), array_dims(a) from av_xid	5;4294967295|[1:3]\n5|[1:1]\n|
create table av_cid (a cid[])	
insert into av_cid values ('{"1","2",NULL}'), (array['1'::cid]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_cid	{1,2,NULL}|1|f|cid|3|3\n{1}|1|t|cid|1|1\n{}||t|cid||0
select '{"1","2",NULL}'::cid[], pg_typeof('{"1","2",NULL}'::cid[]), array['1'::cid, '2'::cid], pg_typeof(array['1'::cid])	{1,2,NULL}|cid[]|{1,2}|cid[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('1'::cid), ('2'::cid)) v(x)	{1,2}|cid[]
select array_to_string(a, ';'), array_dims(a) from av_cid	1;2|[1:3]\n1|[1:1]\n|
create table av_tid (a tid[])	
insert into av_tid values ('{"(0,1)","(10,20)",NULL}'), (array['(0,1)'::tid]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_tid	{"(0,1)","(10,20)",NULL}|(0,1)|f|tid|3|3\n{"(0,1)"}|(0,1)|t|tid|1|1\n{}||t|tid||0
select '{"(0,1)","(10,20)",NULL}'::tid[], pg_typeof('{"(0,1)","(10,20)",NULL}'::tid[]), array['(0,1)'::tid, '(10,20)'::tid], pg_typeof(array['(0,1)'::tid])	{"(0,1)","(10,20)",NULL}|tid[]|{"(0,1)","(10,20)"}|tid[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('(0,1)'::tid), ('(10,20)'::tid)) v(x)	{"(0,1)","(10,20)"}|tid[]
select array_to_string(a, ';'), array_dims(a) from av_tid	(0,1);(10,20)|[1:3]\n(0,1)|[1:1]\n|
create table av_tsvector (a tsvector[])	
insert into av_tsvector values ('{"a:1A b","x y:3",NULL}'), (array['a:1A b'::tsvector]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_tsvector	{"'a':1A 'b'","'x' 'y':3",NULL}|'a':1A 'b'|f|tsvector|3|3\n{"'a':1A 'b'"}|'a':1A 'b'|t|tsvector|1|1\n{}||t|tsvector||0
select '{"a:1A b","x y:3",NULL}'::tsvector[], pg_typeof('{"a:1A b","x y:3",NULL}'::tsvector[]), array['a:1A b'::tsvector, 'x y:3'::tsvector], pg_typeof(array['a:1A b'::tsvector])	{"'a':1A 'b'","'x' 'y':3",NULL}|tsvector[]|{"'a':1A 'b'","'x' 'y':3"}|tsvector[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('a:1A b'::tsvector), ('x y:3'::tsvector)) v(x)	{"'a':1A 'b'","'x' 'y':3"}|tsvector[]
select array_to_string(a, ';'), array_dims(a) from av_tsvector	'a':1A 'b';'x' 'y':3|[1:3]\n'a':1A 'b'|[1:1]\n|
create table av_tsquery (a tsquery[])	
insert into av_tsquery values ('{"a & b","!c | d:*",NULL}'), (array['a & b'::tsquery]), ('{}')	
select a, a[1], a[2] is null, pg_typeof(a[1]), array_length(a, 1), cardinality(a) from av_tsquery	{"'a' & 'b'","!'c' | 'd':*",NULL}|'a' & 'b'|f|tsquery|3|3\n{"'a' & 'b'"}|'a' & 'b'|t|tsquery|1|1\n{}||t|tsquery||0
select '{"a & b","!c | d:*",NULL}'::tsquery[], pg_typeof('{"a & b","!c | d:*",NULL}'::tsquery[]), array['a & b'::tsquery, '!c | d:*'::tsquery], pg_typeof(array['a & b'::tsquery])	{"'a' & 'b'","!'c' | 'd':*",NULL}|tsquery[]|{"'a' & 'b'","!'c' | 'd':*"}|tsquery[]
select array_agg(x), pg_typeof(array_agg(x)) from (values ('a & b'::tsquery), ('!c | d:*'::tsquery)) v(x)	{"'a' & 'b'","!'c' | 'd':*"}|tsquery[]
select array_to_string(a, ';'), array_dims(a) from av_tsquery	'a' & 'b';!'c' | 'd':*|[1:3]\n'a' & 'b'|[1:1]\n|
select pg_typeof(array[1::int2]), pg_typeof(array['x'::varchar]), pg_typeof(array['{}'::json]), pg_typeof(array['{}'::jsonb]), pg_typeof(array[B'1']), pg_typeof(array['26'::oid])	smallint[]|character varying[]|json[]|jsonb[]|bit[]|oid[]
select pg_typeof(array['(1,2)'::point]), pg_typeof(array['[1,3)'::int4range]), pg_typeof(array['1/2A'::pg_lsn]), pg_typeof(array['a'::tsvector]), pg_typeof(array['1'::xid])	point[]|int4range[]|pg_lsn[]|tsvector[]|xid[]
create table at1 (a int2, v varchar, j jsonb, o oid, r int4range, p point)	
insert into at1 values (1, 'x', '{}', 26, '[1,3)', '(1,2)')	
select array[a] a, array[v] v, array[j] j, array[o] o, array[r] r, array[p] p from at1	{1}|{x}|{"{}"}|{26}|{"[1,3)"}|{"(1,2)"}
select (array['x'::char(3)])[1:0], (array['x'::char(3)])[1]	{}|x  
select pg_typeof(array_agg(x)), array_agg(x) from (values ('1'::int2), ('1'::int2)) s(x)	smallint[]|{1,1}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('x'::varchar), ('x'::varchar)) s(x)	character varying[]|{x,x}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('{}'::json), ('{}'::json)) s(x)	json[]|{"{}","{}"}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('{}'::jsonb), ('{}'::jsonb)) s(x)	jsonb[]|{"{}","{}"}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('101'::bit(3)), ('101'::bit(3))) s(x)	bit[]|{101,101}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('1'::varbit), ('1'::varbit)) s(x)	bit varying[]|{1,1}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('26'::oid), ('26'::oid)) s(x)	oid[]|{26,26}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('[1,3)'::int4range), ('[1,3)'::int4range)) s(x)	int4range[]|{"[1,3)","[1,3)"}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('(1,2)'::point), ('(1,2)'::point)) s(x)	point[]|{"(1,2)","(1,2)"}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('0/1'::pg_lsn), ('0/1'::pg_lsn)) s(x)	pg_lsn[]|{0/1,0/1}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('a'::tsvector), ('a'::tsvector)) s(x)	tsvector[]|{'a','a'}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('10.0.0.0/8'::cidr), ('10.0.0.0/8'::cidr)) s(x)	cidr[]|{10.0.0.0/8,10.0.0.0/8}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('n'::name), ('n'::name)) s(x)	name[]|{n,n}
select pg_typeof(array_agg(x)), array_agg(x) from (values ('1'::money), ('1'::money)) s(x)	money[]|{$1.00,$1.00}
create table ag (v varchar, j jsonb, b bit(3), o oid, p point)	
insert into ag values ('x', '{}', '101', 26, '(1,2)')	
select pg_typeof(array_agg(v)), pg_typeof(array_agg(j)), pg_typeof(array_agg(b)), pg_typeof(array_agg(o)), pg_typeof(array_agg(p)) from ag	character varying[]|jsonb[]|bit[]|oid[]|point[]
select array_agg(v), array_agg(j), array_agg(b), array_agg(o), array_agg(p) from ag	{x}|{"{}"}|{101}|{26}|{"(1,2)"}
select pg_typeof(array_agg(x)) from (select v from ag) s(x)	character varying[]
select pg_typeof(array_agg(x)) from (values ('x'::varchar)) s(x)	character varying[]
select pg_typeof(x) from (values ('x'::varchar)) s(x)	character varying
select '{(1,1),(0,0);(2,2),(1,1)}'::box[]	{(1,1),(0,0);(2,2),(1,1)}
select '{"(3,4),(1,2)","(1,1),(0,0)"}'::box[]	ERROR: 22P02: malformed array literal: "{"(3,4),(1,2)","(1,1),(0,0)"}"\nDETAIL: Incorrectly quoted array element.
select '{"(1,2)";"(3,4)" x}'::point[]	ERROR: 22P02: malformed array literal: "{"(1,2)";"(3,4)" x}"\nDETAIL: Incorrectly quoted array element.
create table ac (a point[], b box[], c pg_lsn[], d tid[], e tsquery[], f xid[], g cid[], h circle[])	
select attname, atttypid, format_type(atttypid, atttypmod), attndims from pg_attribute where attrelid = 'ac'::regclass and attnum > 0 order by attnum	a|1017|point[]|1\nb|1020|box[]|1\nc|3221|pg_lsn[]|1\nd|1010|tid[]|1\ne|3645|tsquery[]|1\nf|1011|xid[]|1\ng|1012|cid[]|1\nh|719|circle[]|1
select column_name, data_type, udt_name from information_schema.columns where table_name = 'ac' order by ordinal_position	a|ARRAY|_point\nb|ARRAY|_box\nc|ARRAY|_pg_lsn\nd|ARRAY|_tid\ne|ARRAY|_tsquery\nf|ARRAY|_xid\ng|ARRAY|_cid\nh|ARRAY|_circle
select typname, typelem, typdelim, typcategory from pg_type where oid in (1017, 1020, 3221, 1010, 3645, 1011, 1012, 719) order by oid	_circle|718|,|A\n_tid|27|,|A\n_xid|28|,|A\n_cid|29|,|A\n_point|600|,|A\n_box|603|;|A\n_pg_lsn|3220|,|A\n_tsquery|3615|,|A
select (array['x'::char(3), 'y'])[1:1], pg_typeof((array['x'::char(3), 'y'])[1:1])	{"x  "}|character[]
select array[(select '(1,2)'::point)], pg_typeof(array[(select '(1,2)'::point)])	{"(1,2)"}|point[]
select array[(select '[1,3)'::int4range)], pg_typeof(array[(select '[1,3)'::int4range)])	{"[1,3)"}|int4range[]
select pg_typeof(array[(select 1::int2)])	smallint[]
create function fpt() returns point language sql as 'select ''(1,2)''::point'	
create function frg() returns int4range language sql as 'select ''[1,3)''::int4range'	
select array[fpt()], pg_typeof(array[fpt()])	{"(1,2)"}|point[]
select array[frg(), frg()], pg_typeof(array[frg()])	{"[1,3)","[1,3)"}|int4range[]
select pg_typeof(array[fpt(), null])	point[]
select array_append(array['{"a":1}'::jsonb], '2'), pg_typeof(array_append(array['{"a":1}'::jsonb], '2'))	{"{\"a\": 1}",2}|jsonb[]
select array_prepend('3', array['x'::varchar]), pg_typeof(array_prepend('3', array['x'::varchar]))	{3,x}|character varying[]
select array_append(array['{}'::json], 'oops')	ERROR: 22P02: invalid input syntax for type json\nDETAIL: Token "oops" is invalid.
select array_cat(array['{}'::jsonb], array['[]'::jsonb]), array_remove(array['a'::varchar,'b'], 'a'), array_position(array['a'::varchar,'b'], 'b')	{"{}",[]}|{b}|2
select array_to_string(array['a'::varchar,'b'], ','), unnest(array['{}'::jsonb]), cardinality(array['{}'::json])	a,b|{}|1
select (array['{"a":1}'::jsonb])[1] -> 'a', pg_typeof((array['{}'::json])[1])	1|json
select array[1::int2] || 2, pg_typeof(array[1::int2] || 2), array_append(array[1::int2], 3::int2)	{1,2}|integer[]|{1,3}
select array[null]::int[], pg_typeof(array[null]), array[null, null]::text[]	{NULL}|text[]|{NULL,NULL}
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
fn arrays_of_each_type_are_typed_as_postgres_types_them() {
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
